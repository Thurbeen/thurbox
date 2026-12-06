local theme = require("lib.theme")
local chrome = require("lib.chrome")
local panels = require("lib.panels")
local zen = require("lib.zen-rail.zen")

local function level_of(tree)
  local frame = tree and tree.frame
  return frame and frame.border_type == "thick" and "focused" or "inactive"
end

local function dot(session, selected, inner)
  local status = theme.status(session.status)
  local bar = selected and theme.role("selection_bg") or nil
  return {
    { text = selected and "▌" or " ", style = { fg = theme.accent, bg = bar }, id = session.id },
    { text = status.glyph, style = { fg = status.color, bg = bar, bold = true }, id = session.id },
    { text = string.rep(" ", math.max(0, inner - 2)), style = { bg = bar }, id = session.id },
  }
end

local function rail(tree, ctx)
  local level = level_of(tree)
  local inner = math.max(1, (ctx.width or zen.RAIL_COLS) - 2)
  local rows = math.max(0, (ctx.height or 0) - 2)
  local list = zen.ordered()
  local spacing = #list * 2 <= rows and 2 or 1
  local selected = store.selected
  local lines = {}
  for _, session in ipairs(list) do
    if #lines >= rows then
      break
    end
    lines[#lines + 1] = dot(session, session.id == selected, inner)
    if spacing == 2 then
      lines[#lines + 1] = { { text = "" } }
    end
  end
  return {
    type = "box",
    frame = {
      title = { { text = "≡", style = chrome.title_style(level) } },
      title_align = "center",
      border_type = chrome.border_type(level),
      border_style = chrome.border_style(level),
    },
    children = { { type = "text", text = lines } },
  }
end

local function jump()
  local target = zen.next_needing_you(store.selected)
  if not target then
    command("message", { text = "no session needs you" })
    return
  end
  store["zen_rail.back"] = store.selected
  store.focus_session = target.id
end

local function back()
  local id = store["zen_rail.back"]
  if not id or not zen.find(id) then
    command("message", { text = "nowhere to go back to" })
    return
  end
  store["zen_rail.back"] = store.selected
  store.focus_session = id
end

local function toggle()
  if panels.cols("sessions") then
    panels.set_cols("sessions", nil)
    if store["zen_rail.list_was_shown"] == false then
      panels.hide("sessions")
    end
    return
  end
  store["zen_rail.list_was_shown"] = panels.shown("sessions")
  panels.show("sessions")
  panels.set_cols("sessions", zen.RAIL_COLS, zen.OWNER)
end

return {
  name = zen.OWNER,
  decorates = "sessions",

  events = { "session.status" },

  keys = {
    {
      key = "alt+z",
      action = "zen_rail.toggle",
      desc = "collapse the session list to a rail of status dots, or bring it back",
      scope = "global",
      group = "Panels",
    },
    {
      key = "alt+n",
      action = "zen_rail.jump",
      desc = "jump to the next session that needs you",
      scope = "global",
      group = "Navigation",
    },
    {
      key = "alt+b",
      action = "zen_rail.back",
      desc = "go back to the session you jumped from",
      scope = "global",
      group = "Navigation",
    },
  },

  pills = { { action = "zen_rail.toggle", label = "Zen", priority = 5 } },

  decorate = function(tree, ctx)
    if not panels.cols("sessions") then
      return tree
    end
    return rail(tree, ctx)
  end,

  on_event = function(name, payload)
    if name ~= "session.status" or not panels.cols("sessions") then
      return
    end
    local said = zen.announcement(payload)
    if said then
      command("message", said)
    end
  end,

  on_action = function(action)
    if action == "zen_rail.toggle" then
      toggle()
    elseif action == "zen_rail.jump" then
      jump()
    elseif action == "zen_rail.back" then
      back()
    else
      return false
    end
    return true
  end,
}
