--!strict
-- pinentry-tern window half: the palette command that opens the Settings
-- block on the current host.

local KIND = "pinentry-tern.settings"

tern.command({
	id = "settings",
	title = "Settings",
	icon = "terminal",
	run = function(cx: WindowCx)
		if cx:new_block(KIND, nil, "beside") == nil then
			cx:toast("error", "pinentry-tern is not loaded on this host", "Install the plugin where your panes run.")
		end
	end,
})
