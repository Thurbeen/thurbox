local modal = require("lib.modal")
local panels = require("lib.panels")
local theme = require("lib.theme")
local widgets = require("lib.widgets")
local zen = require("lib.zen-rail.zen")

local PEEK = "zen_rail.peek"
local CARD_COLS = 52
local BORDER_ROWS = 2

local function peeked()
  local id = store[PEEK]
  if type(id) ~= "string" then
    return nil
  end
  return zen.find(id)
end

local function line(spans)
  return { type = "text", len = 1, text = { spans } }
end

local function joined(parts)
  local present = {}
  for _, part in ipairs(parts) do
    if part and part ~= "" then
      present[#present + 1] = part
    end
  end
  return table.concat(present, " · ")
end

local function card(session)
  local room = CARD_COLS - 4 - 3
  local status = theme.status(session.status)
  local since = session.status_since_ms and widgets.time_ago(session.status_since_ms)
  local children = {
    line({
      { text = " " .. status.glyph .. " ", style = { fg = status.color, bold = true } },
      { text = widgets.truncate(session.name or session.id, room), style = { bold = true } },
    }),
    line({
      {
        text = "   " .. widgets.truncate(joined({ session.status, since, session.agent }), room),
        style = { fg = status.color },
      },
    }),
    line({
      {
        text = "   "
          .. widgets.truncate(joined({ session.repo or session.cwd, session.branch }), room),
        style = { fg = theme.secondary },
      },
    }),
  }
  local what = session.notification or session.activity or session.state_why
  if what and what ~= "" then
    children[#children + 1] =
      line({ { text = "   " .. widgets.truncate(what, room), style = { fg = theme.text } } })
  end
  children[#children + 1] = modal.footer({ { "j/k", "other" } }, "Go", { cancel = "Close" })
  local node = modal.frame("peek", {
    cols = CARD_COLS,
    rows = BORDER_ROWS + #children,
    children = children,
  })
  local rail = panels.cols("sessions")
  if rail then
    node.float.at = { x = rail + 1, y = 2 }
  end
  return node
end

local function close()
  store[PEEK] = nil
end

local function show(step)
  local from = store[PEEK] or store.selected
  local current = store.selected
  local session = zen.after(from, step, function(candidate)
    return candidate.id ~= current
  end)
  store[PEEK] = session and session.id or nil
  if not session then
    command("message", { text = "no other session to peek at" })
  end
end

return {
  name = "zen-rail-peek",
  slot = "float",
  floats = true,
  pure = true,
  focusable = false,

  ui_state = function()
    return { open = peeked() ~= nil }
  end,

  keys = {
    {
      key = "alt+e",
      action = "zen_peek.open",
      desc = "peek at another session without leaving yours",
      scope = "global",
      group = "Navigation",
    },
  },

  render = function(_)
    local session = peeked()
    if not session then
      return { type = "text", text = "" }
    end
    return card(session)
  end,

  on_key = function(key)
    local session = peeked()
    if not session then
      return false
    end
    if key.key == "esc" then
      close()
    elseif key.key == "j" or key.key == "down" then
      show(1)
    elseif key.key == "k" or key.key == "up" then
      show(-1)
    elseif key.key == "enter" then
      store["zen_rail.back"] = store.selected
      store.focus_session = session.id
      close()
    end
    return true
  end,

  on_action = function(action)
    if action ~= "zen_peek.open" then
      return false
    end
    if peeked() then
      close()
    else
      store[PEEK] = nil
      show(1)
    end
    return true
  end,
}
