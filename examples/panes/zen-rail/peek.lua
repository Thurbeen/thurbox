local modal = require("lib.modal")
local panels = require("lib.panels")
local theme = require("lib.theme")
local widgets = require("lib.widgets")
local zen = require("lib.zen-rail.zen")

local PEEK = "zen_rail.peek"
local CARD_COLS = 52
local CARD_ROWS = 7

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

local function card(session)
  local inner = CARD_COLS - 4
  local status = theme.status(session.status)
  local since = session.status_since_ms and widgets.time_ago(session.status_since_ms) or ""
  local where = session.repo or session.cwd or ""
  local what = session.notification or session.activity or session.state_why or ""
  local rail = panels.cols("sessions")
  local float = { cols = CARD_COLS, rows = CARD_ROWS }
  local node = modal.frame("peek", {
    cols = CARD_COLS,
    rows = CARD_ROWS,
    children = {
      line({
        { text = " " .. status.glyph .. " ", style = { fg = status.color, bold = true } },
        { text = widgets.truncate(session.name or session.id, inner - 3), style = { bold = true } },
      }),
      line({
        { text = "   " .. (session.status or "") .. " " .. since, style = { fg = status.color } },
        { text = session.agent and ("  · " .. session.agent) or "", style = { fg = theme.muted } },
      }),
      line({
        { text = "   " .. widgets.truncate(where, inner - 3), style = { fg = theme.secondary } },
      }),
      line({
        {
          text = "   " .. widgets.truncate(session.branch or "", inner - 3),
          style = { fg = theme.branch },
        },
      }),
      line({ { text = "   " .. widgets.truncate(what, inner - 3), style = { fg = theme.text } } }),
      modal.footer({ { "j/k", "other" } }, "Go", { cancel = "Close" }),
    },
  })
  if rail then
    float.at = { x = rail + 1, y = 2 }
  end
  node.float = float
  return node
end

local function close()
  store[PEEK] = nil
end

local function show(step)
  local from = store[PEEK] or store.selected
  local session = zen.after(from, step)
  store[PEEK] = session and session.id or nil
  if not session then
    command("message", { text = "no session to peek at" })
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
    if key.key == "esc" or (key.alt and key.key == "e") then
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
