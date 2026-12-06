local ui = require("lib.ui")

local BORDER_ROWS = 2
local BORDER_COLS = 2
local BUTTON_ROWS = 1

local function sessions()
  return (thurbox and thurbox.sessions) or {}
end

local function cursor()
  return ui.cursor("example", sessions())
end

local function open(id)
  if not id then
    return false
  end
  store.selected = id
  command("focus", { text = "agent" })
  return true
end

return {
  name = "example",

  slot = "center",

  focusable = true,

  pure = true,

  keys = {
    { key = "down", action = "example.next", desc = "next session", group = "Example" },
    { key = "up", action = "example.previous", desc = "previous session", group = "Example" },
    { key = "enter", action = "example.open", desc = "open the session", group = "Example" },
  },

  pills = { { action = "example.open", label = "Open", priority = 10 } },

  render = function(ctx)
    local width = math.max(0, (ctx.width or 0) - BORDER_COLS)
    local height = math.max(0, (ctx.height or 0) - BORDER_ROWS - BUTTON_ROWS)
    local items = sessions()
    return ui.panel({
      title = ("%d session(s)"):format(#items),
      focused = ctx.focused,
      body = {
        ui.list({
          items = items,
          cursor = cursor(),
          width = width,
          height = height,
          len = height,
          pad = true,
          on_overflow = "rows",
          row = function(session)
            return ui.row({ width = width }):add(" " .. session.name):spans_list()
          end,
          empty = ui.empty({ title = "No sessions yet", width = width }),
        }),
        {
          type = "text",
          len = BUTTON_ROWS,
          text = {
            ui.row({ width = width })
              :gap()
              :button(" Open ", nil, "action:example.open")
              :spans_list(),
          },
        },
      },
    })
  end,

  on_action = function(action)
    local list = cursor()
    if action == "example.next" then
      list:move(1)
      return true
    end
    if action == "example.previous" then
      list:move(-1)
      return true
    end
    if action == "example.open" then
      return open(list:id())
    end
    return false
  end,

  on_click = function(hit)
    if not hit.id or cursor():select_by_id(hit.id) == nil then
      return false
    end
    if hit.clicks == 2 then
      open(hit.id)
    end
    return true
  end,
}
