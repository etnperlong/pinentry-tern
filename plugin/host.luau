--!strict
-- pinentry-tern host half.
--
-- The spawn filter gives every new shell the hint the pinentry uses to place
-- its dialog beside the asking pane. The Settings block shows what the
-- installed binary reports and offers download, install, uninstall and
-- refresh.

local ui = tern.ui

local PLUGIN_ID = "pinentry-tern"
local STATUS_TIMEOUT_MS = 10 * 1000
local DOWNLOAD_TIMEOUT_MS = 2 * 60 * 1000
local ACTION_TIMEOUT_MS = 30 * 1000
local OUTPUT_LIMIT = 4000

local TARGETS: { [string]: string } = {
	["Linux x86_64"] = "x86_64-unknown-linux-musl",
	["Linux aarch64"] = "aarch64-unknown-linux-musl",
	["Darwin x86_64"] = "x86_64-apple-darwin",
	["Darwin arm64"] = "aarch64-apple-darwin",
}

type Proc = { status: number, stdout: string, stderr: string, timed_out: boolean }
type Cache = { default_ttl: number?, max_ttl: number?, ignore_cache_for_signing: boolean? }
type Status = {
	version: string?,
	exe: string?,
	homedir: string?,
	conf: string?,
	installed: boolean?,
	pinentry_program: string?,
	fallback: string?,
	tern: string?,
	cache: Cache?,
}
type Pins = { version: string?, base: string?, assets: { [string]: string } }
type State = {
	bin: string?,
	status: Status?,
	missing: boolean,
	target: string?,
	target_note: string?,
	pins: Pins,
	busy: string?,
	output: string,
	error: string?,
	at: number?,
}

local function trim(text: string): string
	return string.match(text, "^%s*(.-)%s*$") or ""
end

local function first_line(text: string): string
	return string.match(text, "^[^\n]*") or text
end

local function running(pane: number): boolean
	for _, info in tern.pane.list() do
		if info.pane == pane then
			return true
		end
	end
	return false
end

local function decorate(node: Node, props: { [string]: any }): Node
	local p: { [string]: any } = node.p or {}
	for key, value in props do
		p[key] = value
	end
	node.p = p
	return node
end

local function load_pins(): Pins
	local ok, text = pcall(function()
		return tern.fs.read("pins.json")
	end)
	if not ok then
		return { assets = {} }
	end
	local decoded, value = pcall(tern.json.decode, text)
	if not decoded or type(value) ~= "table" then
		return { assets = {} }
	end
	local assets: { [string]: string } = {}
	if type(value.assets) == "table" then
		for name, digest in value.assets do
			if type(name) == "string" and type(digest) == "string" then
				assets[name] = digest
			end
		end
	end
	return {
		version = if type(value.version) == "string" then value.version else nil,
		base = if type(value.base) == "string" then value.base else nil,
		assets = assets,
	}
end

-- The local install path when it exists, else the name looked up on PATH.
local function binary_path(): string
	local home = tern.getenv("HOME")
	if home and home ~= "" then
		local path = home .. "/.local/bin/" .. PLUGIN_ID
		if tern.fs.exists(path) then
			return path
		end
	end
	return PLUGIN_ID
end

local function output_of(result: Proc): string
	local text = result.stdout
	if result.stderr ~= "" then
		text = if text == "" then result.stderr else text .. "\n" .. result.stderr
	end
	text = trim(text)
	if text == "" then
		text = if result.timed_out then "timed out" else "exit " .. result.status
	end
	return string.sub(text, 1, OUTPUT_LIMIT)
end

local function hours(seconds: number?): string
	if seconds == nil then
		return "—"
	end
	if seconds % 3600 == 0 then
		return string.format("%d h", math.floor(seconds / 3600))
	end
	return string.format("%.1f h", seconds / 3600)
end

local function scan(state: State, cx: BlockCx)
	local bin = binary_path()
	state.bin = bin
	state.missing = false
	local ok, err = pcall(function()
		tern.process.run({ bin, "status", "--json" }, { timeout_ms = STATUS_TIMEOUT_MS }, function(result)
			if not running(cx.pane) then
				return
			end
			state.busy = nil
			state.at = tern.now()
			if result.status ~= 0 then
				state.status = nil
				local message = trim(result.stderr)
				state.error = if message ~= "" then message else "status exited " .. result.status
			else
				local decoded, value = pcall(tern.json.decode, result.stdout)
				if decoded and type(value) == "table" then
					state.status = value
					state.error = nil
				else
					state.status = nil
					state.error = "could not read the status JSON"
				end
			end
			cx:render()
		end)
	end)
	if not ok then
		state.busy = nil
		state.status = nil
		local message = tostring(err)
		if string.find(message, "No such file") or string.find(message, "not found") then
			state.missing = true
			state.error = nil
		else
			state.error = first_line(message)
		end
		cx:render()
	end
end

local function refresh(state: State, cx: BlockCx)
	if state.busy then
		return
	end
	state.busy = "refresh"
	state.error = nil
	state.output = ""
	state.pins = load_pins()
	local ok = pcall(function()
		tern.process.run({ "uname", "-sm" }, { timeout_ms = 2000 }, function(result)
			if not running(cx.pane) then
				return
			end
			local line = trim(result.stdout)
			if line == "" then
				line = "unknown"
			end
			state.target = TARGETS[line]
			state.target_note = if state.target then nil else line
			scan(state, cx)
		end)
	end)
	if not ok then
		state.target = nil
		state.target_note = nil
		scan(state, cx)
	end
end

local function install(state: State, cx: BlockCx, remove: boolean)
	if state.busy then
		return
	end
	local bin = state.bin or binary_path()
	local verb = if remove then "uninstall" else "install"
	state.busy = verb
	state.error = nil
	state.output = ""
	local ok, err = pcall(function()
		tern.process.run({ bin, verb, "-y" }, { timeout_ms = ACTION_TIMEOUT_MS }, function(result)
			if not running(cx.pane) then
				return
			end
			state.busy = nil
			state.output = output_of(result)
			if result.status == 0 then
				cx:toast("success", "pinentry-tern " .. verb .. "ed", state.output)
				scan(state, cx)
			else
				state.error = "pinentry-tern " .. verb .. " exited " .. result.status
				cx:toast("error", "pinentry-tern " .. verb .. " failed", state.output)
				cx:render()
			end
		end)
	end)
	if not ok then
		state.busy = nil
		state.error = first_line(tostring(err))
		cx:render()
	end
end

local function download(state: State, cx: BlockCx)
	if state.busy then
		return
	end
	local pins = state.pins
	if not pins.version or not pins.base then
		state.error = "no release is pinned yet"
		cx:render()
		return
	end
	if not state.target then
		state.error = "unsupported platform: " .. (state.target_note or "unknown")
		cx:render()
		return
	end
	local expected = pins.assets[state.target]
	if not expected then
		state.error = "no checksum is pinned for " .. state.target
		cx:render()
		return
	end
	local home = tern.getenv("HOME")
	if not home or home == "" then
		state.error = "$HOME is not set"
		cx:render()
		return
	end
	local dir = home .. "/.local/bin"
	local temporary = dir .. "/" .. PLUGIN_ID .. ".download"
	local final = dir .. "/" .. PLUGIN_ID
	local url = pins.base .. PLUGIN_ID .. "-" .. state.target
	state.busy = "download"
	state.error = nil
	state.output = "Fetching " .. url
	local ok, err = pcall(function()
		tern.fetch(url, { timeout_ms = DOWNLOAD_TIMEOUT_MS }, function(result)
			if not running(cx.pane) then
				return
			end
			if result.error then
				state.busy = nil
				state.error = "download failed: " .. result.error
				state.output = ""
				cx:render()
				return
			end
			if result.status ~= 200 then
				state.busy = nil
				state.error = "download failed: HTTP " .. result.status
				state.output = ""
				cx:render()
				return
			end
			local got = tern.sha256(result.body)
			local want = string.lower(expected)
			if got ~= want then
				state.busy = nil
				state.error = "checksum mismatch\n  expected " .. want .. "\n  got      " .. got
				state.output = ""
				cx:render()
				return
			end
			local written = pcall(function()
				tern.fs.mkdir(dir)
				tern.fs.write(temporary, result.body)
			end)
			if not written then
				state.busy = nil
				state.error = "cannot write " .. temporary
				state.output = ""
				cx:render()
				return
			end
			local chmod_ok = pcall(function()
				tern.process.run({ "chmod", "755", temporary }, { timeout_ms = 10000 }, function(chmod)
					if not running(cx.pane) then
						return
					end
					if chmod.status ~= 0 then
						state.busy = nil
						state.error = "chmod failed: " .. output_of(chmod)
						cx:render()
						return
					end
					tern.process.run({ "mv", "-f", temporary, final }, { timeout_ms = 10000 }, function(moved)
						if not running(cx.pane) then
							return
						end
						if moved.status ~= 0 then
							state.busy = nil
							state.error = "move failed: " .. output_of(moved)
							cx:render()
							return
						end
						state.output = "Installed " .. final
						cx:toast("success", "pinentry-tern " .. pins.version, "Downloaded, verified and installed")
						scan(state, cx)
					end)
				end)
			end)
			if not chmod_ok then
				state.busy = nil
				state.error = "cannot run chmod or mv"
				cx:render()
			end
		end)
	end)
	if not ok then
		state.busy = nil
		state.error = "download failed: " .. first_line(tostring(err))
		cx:render()
	end
end

local settings: BlockDef<State> = {
	font = "sans",

	init = function(cx, _args, _saved)
		local state: State = {
			bin = nil,
			status = nil,
			missing = false,
			target = nil,
			target_note = nil,
			pins = load_pins(),
			busy = nil,
			output = "",
			error = nil,
			at = nil,
		}
		refresh(state, cx)
		return state
	end,

	title = function(state)
		local status = state.status
		if status and status.version then
			return PLUGIN_ID .. " " .. status.version
		end
		return PLUGIN_ID
	end,

	view = function(state, _cx)
		local pins = state.pins
		local status = state.status

		local function action(label: string, act: string, opts: {
			variant: ("default" | "primary" | "quiet" | "danger")?,
			keys: { string }?,
			disabled: (boolean | string)?,
		}): Node
			local disabled = opts.disabled
			if disabled == nil and state.busy and state.busy ~= act then
				disabled = "Busy"
			end
			return ui.button(label, {
				variant = opts.variant,
				keys = opts.keys,
				disabled = disabled,
				busy = state.busy == act,
				actions = { click = act },
			})
		end

		local badge: Node
		if state.busy then
			badge = ui.badge("Working…", "info")
		elseif status and status.installed == true then
			badge = ui.badge("Installed", "success")
		elseif status and status.installed == false then
			badge = ui.badge("Not installed", "warning")
		else
			badge = ui.badge("Unknown", "muted")
		end

		local head = decorate(ui.row({
			ui.text({
				ui.span("pinentry-tern", "title"),
				ui.span("  GnuPG pinentry in a Tern pane", "muted"),
			}),
			ui.row({
				badge,
				action("Refresh", "refresh", { keys = { "r" } }),
			}),
		}), { justify = "between", align = "center" })

		local binary_value: any = { ui.span(state.bin or "—", "code") }
		if state.missing then
			binary_value = { ui.span(state.bin or "—", "code"), ui.span("   not found", "warning") }
		end

		local release_value: any = { ui.span("none pinned yet", "muted") }
		if pins.version then
			release_value = {
				ui.span("v" .. pins.version, "num"),
				ui.span(" · "),
				ui.span(state.target or ("unsupported: " .. (state.target_note or "unknown")), "code"),
			}
		end

		local binary_facts: { { any } } = {
			{ "Binary", binary_value },
			{ "Version", if status and status.version then status.version else "—" },
			{ "Release", release_value },
		}

		local installed_value: any = { ui.span("unknown", "muted") }
		if status then
			if status.installed == true then
				installed_value = { ui.span("yes", "success") }
			elseif status.installed == false then
				installed_value = { ui.span("no", "warning") }
			end
		end

		local cache_value: any = { ui.span("unknown", "muted") }
		if status and status.cache then
			cache_value = {
				ui.span(hours(status.cache.default_ttl) .. " default · " .. hours(status.cache.max_ttl) .. " max"),
			}
		end

		local agent_facts: { { any } } = {
			{ "Installed", installed_value },
			{ "pinentry-program", if status and status.pinentry_program then status.pinentry_program else "—" },
			{ "Fallback", if status and status.fallback then status.fallback else "—" },
			{ "gpg home", if status and status.homedir then status.homedir else "—" },
			{ "gpg-agent.conf", if status and status.conf then status.conf else "—" },
			{ "Cache TTL", cache_value },
		}

		local buttons: { Node } = {}
		if pins.version and state.target then
			local reason: (boolean | string)? = nil
			if not pins.assets[state.target] then
				reason = "No checksum pinned for " .. state.target
			end
			table.insert(buttons, action("Download v" .. pins.version, "download", {
				variant = "primary",
				keys = { "d" },
				disabled = reason,
			}))
		end
		local missing_reason: (boolean | string)? = if state.missing then "Download it first" else nil
		table.insert(buttons, action("Install", "install", { keys = { "i" }, disabled = missing_reason }))
		table.insert(buttons, action("Uninstall", "uninstall", { keys = { "u" }, disabled = missing_reason }))
		table.insert(buttons, action("Refresh", "refresh", { keys = { "r" } }))

		local children: { Node } = {
			head,
			ui.card("Binary", {
				ui.kv(binary_facts :: any),
				ui.row(buttons),
			}, { key = "binary" }),
			ui.card("gpg-agent", {
				ui.kv(agent_facts :: any),
			}, { key = "agent" }),
		}

		if state.error then
			table.insert(children, ui.card("Command failed", {
				ui.code(state.error),
			}, { key = "error", tone = "error" }))
		end

		if state.output ~= "" then
			table.insert(children, ui.section("Last command", {
				ui.code(state.output),
			}))
		end

		return {
			main = ui.col(children),
			dock = ui.row({
				ui.text({
					ui.span("r", "code"),
					ui.span(" refresh · "),
					ui.span("i", "code"),
					ui.span(" install · "),
					ui.span("u", "code"),
					ui.span(" uninstall · "),
					ui.span("q", "code"),
					ui.span(" close", "muted"),
				}),
			}),
		}
	end,

	key = function(state, key, cx)
		if key.name == "r" then
			refresh(state, cx)
		elseif key.name == "d" then
			download(state, cx)
		elseif key.name == "i" then
			install(state, cx, false)
		elseif key.name == "u" then
			install(state, cx, true)
		elseif key.name == "escape" or key.name == "q" then
			cx:exit(0)
		else
			return false
		end
		return true
	end,

	event = function(state, ev, cx)
		if ev.ev ~= "action" then
			return
		end
		if ev.act == "refresh" then
			refresh(state, cx)
		elseif ev.act == "download" then
			download(state, cx)
		elseif ev.act == "install" then
			install(state, cx, false)
		elseif ev.act == "uninstall" then
			install(state, cx, true)
		end
	end,
}

tern.block.define("settings", settings)

-- The hint the binary reads to place its dialog. It never overrides a
-- PINENTRY_USER_DATA the user set for another pinentry.
tern.on("spawn", function(spec: SpawnSpec): SpawnSpec?
	local pane = spec.env.TERN_PANE
	if pane == nil or pane == "" then
		return nil
	end
	local inherited = tern.getenv("PINENTRY_USER_DATA")
	if inherited ~= nil and inherited ~= "" then
		return nil
	end
	spec.env.PINENTRY_USER_DATA = "tern-pane:" .. pane
	return spec
end)
