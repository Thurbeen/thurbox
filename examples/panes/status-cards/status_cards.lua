local scroll = require("lib.scroll")
local theme = require("lib.theme")
local ui = require("lib.ui")
local widgets = require("lib.widgets")

local NAME = "status-cards"
local TREE = "sessions"

local GROUPS = {
  {
    title = "NEEDS YOU",
    role = "status_blocked",
    states = { blocked = true, failed = true, error = true, unreachable = true },
  },
  {
    title = "WORKING",
    role = "status_working",
    states = { working = true, background = true, running = true },
  },
  { title = "READY FOR REVIEW", role = "status_done", states = { done = true } },
  { title = "IDLE", role = "status_idle" },
}

local NEEDS_YOU = { blocked = true, failed = true, error = true, unreachable = true, done = true }

local GAUGE_COLS = 6
local SPARK_COLS = 10
local CONTEXT_WARN_RATIO = 0.7
local SPARK_GLYPHS = { "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█" }
local FULL_CPU_PERCENT = 100

local SESSION_MENU = {
  { label = "Open", action = "sessions.open" },
  { label = "Rename", action = "sessions.rename" },
  { label = "Open in editor", action = "sessions.editor" },
  { label = "Start", action = "sessions.start" },
  { label = "Pause", action = "sessions.pause" },
  { label = "Keep alive", action = "sessions.keep_alive" },
  { label = "Restart", action = "sessions.restart" },
  { label = "Restart fresh", action = "sessions.restart_fresh" },
  "sep",
  { label = "Delete", action = "sessions.delete" },
}

local FORWARDED = {
  [NAME .. ".start"] = "sessions.start",
  [NAME .. ".pause"] = "sessions.pause",
  [NAME .. ".keep_alive"] = "sessions.keep_alive",
  [NAME .. ".restart"] = "sessions.restart",
}

local CURSOR_OPTS = {
  id = "id",
  steer = "selected",
  request = "focus_session",
}

local cpu_history = {}
local sampled_metrics

local function sample_cpu()
  local metrics = thurbox.metrics
  if rawequal(metrics, sampled_metrics) then
    return
  end
  sampled_metrics = metrics
  local per_session = (metrics and metrics.sessions) or {}
  local kept = {}
  for _, session in ipairs(thurbox.sessions or {}) do
    local history = cpu_history[session.id] or {}
    local cpu = per_session[session.id] and per_session[session.id].cpu_percent
    if cpu then
      history[#history + 1] = cpu
      if #history > SPARK_COLS then
        table.remove(history, 1)
      end
    end
    kept[session.id] = history
  end
  cpu_history = kept
end

local function group_of(status)
  for index, group in ipairs(GROUPS) do
    if group.states == nil or group.states[status] then
      return index
    end
  end
  return #GROUPS
end

local function grouped()
  local members = {}
  for index = 1, #GROUPS do
    members[index] = {}
  end
  for _, session in ipairs(thurbox.sessions or {}) do
    local list = members[group_of(session.status)]
    list[#list + 1] = session
  end
  local cards = {}
  for _, list in ipairs(members) do
    for _, session in ipairs(list) do
      cards[#cards + 1] = session
    end
  end
  return cards, members
end

local function compact()
  return state.compact == true
end

local function age(session)
  local since = session.status_since_ms
  if not since then
    return ""
  end
  local seconds = math.floor(math.max(0, widgets.now_ms() - since) / 1000)
  if seconds < 60 then
    return seconds .. "s"
  elseif seconds < 3600 then
    return math.floor(seconds / 60) .. "m"
  elseif seconds < 86400 then
    return math.floor(seconds / 3600) .. "h"
  end
  return math.floor(seconds / 86400) .. "d"
end

local function sparkline(session_id)
  local history = cpu_history[session_id]
  if not history or #history == 0 then
    return ""
  end
  local glyphs = {}
  for index, cpu in ipairs(history) do
    local ratio = math.max(0, math.min(cpu / FULL_CPU_PERCENT, 1))
    glyphs[index] = SPARK_GLYPHS[math.floor(ratio * (#SPARK_GLYPHS - 1) + 0.5) + 1]
  end
  return table.concat(glyphs)
end

local function context_ratio(session_id)
  local per_session = thurbox.metrics and thurbox.metrics.sessions
  local agent = per_session and per_session[session_id] and per_session[session_id].agent
  local percent = agent and agent.context_used_percent
  return percent and math.max(0, math.min(percent / 100, 1)) or nil
end

local function gauge_spans(ratio)
  local filled = math.floor(ratio * GAUGE_COLS + 0.5)
  local colour = ratio < CONTEXT_WARN_RATIO and theme.info or theme.warn
  return {
    { text = string.rep("█", filled), style = { fg = colour } },
    { text = string.rep("░", GAUGE_COLS - filled), style = { fg = theme.muted } },
  }
end

local function place(session)
  local parts = {}
  if session.host and session.host ~= "" then
    parts[#parts + 1] = session.host
  end
  parts[#parts + 1] = session.repo or session.cwd or ""
  if session.branch and session.branch ~= "" then
    parts[#parts + 1] = session.branch
  end
  return table.concat(parts, " · ")
end

local function doing(session)
  if session.status == "blocked" and session.notification then
    return session.notification
  end
  return session.activity or session.state_why or session.status
end

local function marker(selected)
  if selected then
    return { text = "▌", style = { fg = theme.accent } }
  end
  return { text = " " }
end

local INDENT = { text = "   " }

local function cols(spans)
  local total = 0
  for _, span in ipairs(spans) do
    total = total + widgets.len(span.text)
  end
  return total
end

local function line(selected, lead, text, text_style, right, width)
  local fixed = cols({ marker(selected), lead }) + cols(right)
  local shown = widgets.truncate(text, math.max(1, width - fixed))
  local spans = {
    marker(selected),
    lead,
    { text = shown, style = text_style },
    { text = string.rep(" ", math.max(0, width - fixed - widgets.len(shown))) },
  }
  for _, span in ipairs(right) do
    spans[#spans + 1] = span
  end
  return spans
end

local function headline(session, ctx, width, selected, right)
  local status =
    ui.status(session.status, ctx.elapsed, ui.printing(session.id), session.status_source)
  local glyph = { text = " " .. status.glyph .. " ", style = { fg = status.color } }
  return line(selected, glyph, session.name, { fg = theme.text, bold = true }, right, width)
end

local function title_line(session, ctx, width, selected)
  local when = { text = age(session) .. " ", style = { fg = theme.muted } }
  return headline(session, ctx, width, selected, { when })
end

local function compact_line(session, group, ctx, width, selected)
  return headline(session, ctx, width, selected, {
    { text = sparkline(session.id), style = { fg = theme.role(group.role) } },
    { text = " " .. age(session) .. " ", style = { fg = theme.muted } },
  })
end

local function place_line(session, width, selected)
  local ratio = context_ratio(session.id)
  local right = ratio and gauge_spans(ratio) or {}
  right[#right + 1] = { text = " " }
  return line(selected, INDENT, place(session), { fg = theme.muted }, right, width)
end

local function activity_line(session, group, width, selected)
  local tone = session.status == "blocked" and theme.role(group.role) or theme.secondary
  return line(selected, INDENT, doing(session), { fg = tone }, {
    { text = sparkline(session.id), style = { fg = theme.role(group.role) } },
    { text = " " },
  }, width)
end

local function header_line(group, count, width)
  local colour = theme.role(group.role)
  local label = " " .. group.title .. " · " .. count .. " "
  local rule = string.rep("─", math.max(0, width - widgets.len(label) - 1))
  return {
    { text = label, style = { fg = colour, bold = true } },
    { text = rule, style = { fg = theme.muted } },
  }
end

local function entries(members, ctx, width, selected_id)
  local list = {}
  local folded = compact()
  for index, group in ipairs(GROUPS) do
    local sessions = members[index]
    if #sessions > 0 then
      if #list > 0 then
        list[#list + 1] = { lines = { {} } }
      end
      list[#list + 1] = { lines = { header_line(group, #sessions, width) } }
      for nth, session in ipairs(sessions) do
        local selected = session.id == selected_id
        local lines
        if folded then
          lines = { compact_line(session, group, ctx, width, selected) }
        else
          lines = {
            title_line(session, ctx, width, selected),
            place_line(session, width, selected),
            activity_line(session, group, width, selected),
          }
        end
        list[#list + 1] = { lines = lines, session = session, selected = selected }
        if not folded and nth < #sessions then
          list[#list + 1] = { lines = { {} } }
        end
      end
    end
  end
  return list
end

local function selected_entry(list)
  for index, entry in ipairs(list) do
    if entry.selected then
      return index
    end
  end
  return 1
end

local function card_node(entry)
  local node = { type = "text", len = #entry.lines, text = entry.lines }
  if entry.session then
    node.id = entry.session.id
    node.role = "row"
    if entry.selected then
      node.style = { bg = theme.role("selection_bg") }
    end
  end
  return node
end

local function body(list, height)
  local heights = {}
  for index, entry in ipairs(list) do
    heights[index] = #entry.lines
  end
  local first, visible =
    scroll.window_variable(heights, state.offset or 0, selected_entry(list), height)
  state.offset = first - 1
  local children = {}
  for index = first, first + visible - 1 do
    children[#children + 1] = card_node(list[index])
  end
  return { type = "box", children = children }
end

local function cursor(cards)
  return ui.cursor("cards", cards, CURSOR_OPTS)
end

local function select_card(id)
  return id ~= nil and cursor(grouped()):select_by_id(id) ~= nil
end

local function select_next_needing_you(cards, from)
  for offset = 1, #cards do
    local index = (from - 1 + offset) % #cards + 1
    if NEEDS_YOU[cards[index].status] then
      return index
    end
  end
  return nil
end

local function open_menu_for(session, hit)
  local items = {}
  for _, entry in ipairs(SESSION_MENU) do
    if type(entry) == "table" and entry.action == "sessions.keep_alive" and session.keep_alive then
      entry = { label = "Stop keeping alive", action = entry.action }
    end
    items[#items + 1] = entry
  end
  store.menu = {
    at = { x = hit.screen_x, y = hit.screen_y },
    items = items,
    target = session.id,
    target_argument = "session_id",
  }
end

local function open_pane_menu(hit)
  store.menu = {
    at = { x = hit.screen_x, y = hit.screen_y },
    items = {
      { label = "New session", action = "new_session.open" },
      { label = "Show the tree", action = NAME .. ".switch" },
    },
  }
end

return {
  name = NAME,
  slot = "sessions",
  slot_mode = "switch",
  order = 5,
  focusable = true,
  pure = true,

  keys = {
    { key = "j", action = NAME .. ".next", desc = "next card", group = "Cards" },
    { key = "k", action = NAME .. ".previous", desc = "previous card", group = "Cards" },
    { key = "down", action = NAME .. ".next", desc = "next card", group = "Cards" },
    { key = "up", action = NAME .. ".previous", desc = "previous card", group = "Cards" },
    { key = "g", action = NAME .. ".first", desc = "first card", group = "Cards" },
    { key = "G", action = NAME .. ".last", desc = "last card", group = "Cards" },
    { key = "enter", action = NAME .. ".open", desc = "open the session", group = "Cards" },
    {
      key = "n",
      action = NAME .. ".next_attention",
      desc = "next session needing you",
      group = "Cards",
    },
    { key = "v", action = NAME .. ".density", desc = "cards or compact rows", group = "Cards" },
    { key = "s", action = NAME .. ".start", desc = "start a stopped session", group = "Cards" },
    { key = "p", action = NAME .. ".pause", desc = "pause a running session", group = "Cards" },
    {
      key = "a",
      action = NAME .. ".keep_alive",
      desc = "keep a session from pausing when idle",
      group = "Cards",
    },
    { key = "R", action = NAME .. ".restart", desc = "restart a session", group = "Cards" },
    {
      key = "alt+v",
      action = NAME .. ".switch",
      desc = "switch the session column between cards and tree",
      scope = "global",
      group = "Panels",
    },
  },

  actions = {
    {
      name = NAME .. ".select",
      desc = "select a session's card",
      effect = "ui-write",
      args = { { name = "session_id", kind = "string", required = true } },
    },
  },

  pills = { { action = NAME .. ".switch", label = "Cards/Tree", priority = 5 } },

  render = function(ctx)
    local width = math.max(0, ctx.width or 0)
    local height = math.max(0, ctx.height or 0)
    if width < 2 or height < 2 then
      return { type = "text", text = "" }
    end
    sample_cpu()
    local inner_width = width - 2
    local cards, members = grouped()
    local chosen = cursor(cards)

    local content
    if #cards == 0 then
      content = {
        type = "text",
        text = ui.empty({
          title = "No sessions yet",
          width = inner_width,
          hint = "%s new session",
          hint_action = "new_session.open",
        }),
      }
    else
      content = body(entries(members, ctx, inner_width, chosen:id()), height - 2)
    end

    return ui.panel({
      title = "Sessions",
      focused = ctx.focused,
      overlay_right = {
        { text = compact() and " compact " or " cards ", style = { fg = theme.muted } },
      },
      body = content,
    })
  end,

  on_click = function(hit)
    if not hit.id or not select_card(hit.id) then
      return false
    end
    if hit.clicks == 2 then
      command("focus", { text = "agent" })
    end
    return true
  end,

  on_context = function(hit)
    if not hit.id then
      open_pane_menu(hit)
      return true
    end
    local cards = grouped()
    local at = cursor(cards):select_by_id(hit.id)
    if at == nil then
      return false
    end
    open_menu_for(cards[at], hit)
    return true
  end,

  on_action = function(action, args)
    if action == NAME .. ".select" then
      if not select_card(args and args.session_id) then
        command("message", { text = "that session is gone", level = "error" })
      end
      return true
    end
    if action == NAME .. ".switch" then
      local showing_cards = thurbox.focus == NAME
      command("focus", { text = showing_cards and TREE or NAME })
      return true
    end
    if action == NAME .. ".density" then
      state.compact = not compact()
      return true
    end
    local cards = grouped()
    if #cards == 0 then
      return false
    end
    local chosen = cursor(cards)
    if action == NAME .. ".next" then
      chosen:move(1)
    elseif action == NAME .. ".previous" then
      chosen:move(-1)
    elseif action == NAME .. ".first" then
      chosen:select(1)
    elseif action == NAME .. ".last" then
      chosen:select(#cards)
    elseif action == NAME .. ".open" then
      command("focus", { text = "agent" })
    elseif action == NAME .. ".next_attention" then
      local found = select_next_needing_you(cards, chosen.index)
      if found then
        chosen:select(found)
      else
        command("message", { text = "no sessions need you" })
      end
    elseif FORWARDED[action] then
      command("action", { text = FORWARDED[action], session = chosen:id() })
    else
      return false
    end
    return true
  end,
}
