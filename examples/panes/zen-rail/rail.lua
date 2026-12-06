local theme = require("lib.theme")
local chrome = require("lib.chrome")
local panels = require("lib.panels")
local zen = require("lib.zen-rail.zen")

local function level_of(tree)
  local frame = tree and tree.frame
  return frame and frame.border_type == "thick" and "focused" or "inactive"
end

local function list_rows(node, out)
  if node.role == "row" and node.id then
    out[#out + 1] = node.id
    return out
  end
  for _, child in ipairs(node.children or {}) do
    list_rows(child, out)
  end
  return out
end

local function dot(id, session, selected, inner)
  local bar = selected and theme.role("selection_bg") or nil
  local glyph, colour = "·", theme.muted
  if session then
    local status = theme.status(session.status)
    glyph, colour = status.glyph, status.color
  end
  return {
    { text = selected and "▌" or " ", style = { fg = theme.accent, bg = bar }, id = id },
    { text = glyph, style = { fg = colour, bg = bar, bold = session ~= nil }, id = id },
    { text = string.rep(" ", math.max(0, inner - 2)), style = { bg = bar }, id = id },
  }
end

local function rail(tree, ctx)
  local level = level_of(tree)
  local inner = math.max(1, (ctx.width or zen.RAIL_COLS) - 2)
  local selected = store.selected
  local lines = {}
  for _, id in ipairs(list_rows(tree, {})) do
    local session = zen.find(id)
    lines[#lines + 1] = dot(id, session, session ~= nil and id == selected, inner)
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
      key = "alt+j",
      action = "zen_rail.jump",
      desc = "jump to the next session that needs you",
      scope = "global",
      group = "Navigation",
    },
    {
      key = "alt+h",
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
