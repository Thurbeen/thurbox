local fuzzy = require("lib.fuzzy")
local theme = require("lib.theme")
local ui = require("lib.ui")
local widgets = require("lib.widgets")
local textinput = require("lib.textinput")
local hover = require("lib.hover")
local session_model = require("lib.session_model")

local NAME = "palette"
local OPEN = "palette.open"
local NEXT = "palette.next"
local PREVIOUS = "palette.previous"
local RUN = "palette.run"
local ACTS = "palette.acts"
local CLOSE = "palette.close"
local OPEN_KEYS = "palette.keys"

local WANT_CONTENT = "want_content"
local WANT_SESSIONS = "want_content.sessions"
local REVEAL = "terminal.reveal"
local TRANSCRIPT_MIN_CHARS = 3
local TRANSCRIPT_ROWS = 4
local RECENT_KEPT = 6
local NEEDS_YOU_SHOWN = 3
local PREVIEW_COLS = 34
local PREVIEW_MIN_INNER = 76
local MAX_COLS = 100
local MIN_QUERY_COLS = 20
local ROW_ID = "row:"
local ACT_ID = "act:"
local CHIP_ID = "chip:"
local MAX_ROWS = 24
local MIN_COLS = 30
local MIN_ROWS = 10
local SCREEN_MARGIN_COLS = 4
local SCREEN_MARGIN_ROWS = 2
local BORDER = 2
local CHROME_ROWS = 4
local RULE_COLS = 3
local GUTTER_COLS = 4
local HINT_GAP_COLS = 2
local GLYPH_COLS = 2
local RIGHT_MARGIN_COLS = 1
local LABEL_COLS = 8
local SUBSTRING_BONUS = 1000
local SUBSEQUENCE_BASE = 500
local POSITION_WEIGHT = 100
local THEME_SCOPE = "#"
local ACTION_SCOPE = ">"
local HOST_SCOPE = "@"
local KEYS_SCOPE = "?"
local UNGROUPED = "Other"
local PROMPT = " ❯ "
local PROMPT_COLS = 3
local GRADIENT_STEPS = 6
local GRADIENT_FROM = 0.42
local GRADIENT_TO = 0.12
local PILL_TINT = 0.28
local TRACK_TINT = 0.22
local GAUGE_SUFFIX_COLS = 5
local EIGHTHS = { "▏", "▎", "▍", "▌", "▋", "▊", "▉" }
local MS_PER_MINUTE = 60000
local MINUTES_PER_HOUR = 60
local ARROWS = { up = "↑", down = "↓" }
local THEME_PREFIX = "Theme: "
local THEME_PREFIX_CHARS = widgets.chars(THEME_PREFIX)

local SUGGESTED = {
  "new_session.open",
  "search.open",
  "settings.open",
  "help.open",
  "kernel.reload",
}

local ACTION_GLYPHS = {
  ["new_session.open"] = { glyph = "+", role = "text_primary" },
  ["search.open"] = { glyph = "/", role = "status_done" },
  ["settings.open"] = { glyph = "◇", role = "text_primary" },
  ["help.open"] = { glyph = "?", role = "text_primary" },
  ["kernel.reload"] = { glyph = "≈", role = "text_primary" },
  ["themes.open"] = { glyph = "◐", role = "accent" },
}

local SESSION_ACTS = {
  { action = "sessions.open", label = "Open it", glyph = "→", role = "accent" },
  { action = "sessions.rename", label = "Rename", glyph = "✎", role = "text_secondary" },
  {
    action = "sessions.start",
    label = "Start",
    glyph = "▶",
    role = "status_idle",
    stopped = true,
  },
  {
    action = "sessions.pause",
    label = "Pause",
    glyph = "‖",
    role = "status_working",
    live = true,
  },
  { action = "sessions.keep_alive", label = "Keep alive", glyph = "∞", role = "text_secondary" },
  { action = "sessions.restart", label = "Restart", glyph = "↻", role = "text_secondary" },
  { action = "sessions.delete", label = "Delete", glyph = "✗", role = "danger" },
}

local SWATCHES = {
  "accent",
  "status_done",
  "status_idle",
  "status_working",
  "danger",
  "branch_name",
  "keybind_hint",
}
local SWATCH_STATES = { "working", "blocked", "done", "idle" }

local function trimmed(text)
  return text:match("^%s*(.-)%s*$")
end

local function scope_of(query)
  local first = query:sub(1, 1)
  if first == THEME_SCOPE then
    return "themes", trimmed(query:sub(2))
  elseif first == ACTION_SCOPE then
    return "actions", trimmed(query:sub(2))
  elseif first == HOST_SCOPE then
    return "hosts", trimmed(query:sub(2))
  elseif first == KEYS_SCOPE then
    return "keys", trimmed(query:sub(2))
  end
  return "everything", trimmed(query)
end

local function selection_band()
  return { bg = theme.role("selection_bg") }
end

local function rank(needle, label)
  if needle == "" then
    return 0, {}
  end
  local positions = fuzzy.match(needle, label)
  if not positions then
    return nil
  end
  local start = label:lower():find(needle:lower(), 1, true)
  local spread = positions[#positions] - positions[1]
  local placement = start and SUBSTRING_BONUS - start or SUBSEQUENCE_BASE - spread
  local score = placement * POSITION_WEIGHT - widgets.len(label)
  return score, positions
end

local function best_of(needle, fields)
  local top, top_positions, top_label
  for _, label in ipairs(fields) do
    local score, positions = rank(needle, label)
    if score and (not top or score > top) then
      top, top_positions, top_label = score, positions, label
    end
  end
  return top, top_positions, top_label
end

local function sorted(found)
  table.sort(found, function(a, b)
    if a.score ~= b.score then
      return a.score > b.score
    end
    return a.label < b.label
  end)
  return found
end

local function session_by_id(id)
  for _, session in ipairs(thurbox.sessions or {}) do
    if session.id == id then
      return session
    end
  end
  return nil
end

local function session_item(session, hint, positions)
  local status = ui.session_status(session, 0)
  return {
    kind = "session",
    key = session.id,
    session = session,
    label = session.name or session.id,
    positions = positions,
    glyph = status.glyph,
    colour = status.color,
    hint = hint
      or (session.status == "blocked" and "needs you")
      or (session.recovery and session_model.state_text(session))
      or session.status,
  }
end

local HIDDEN = {
  ["palette.open"] = true,
  ["core.quit"] = true,
  ["session.focus"] = true,
  ["kernel.focus_previous"] = true,
  ["kernel.focus_next"] = true,
  ["kernel.perf_hud"] = true,
}

local function runnable(entry)
  for _, argument in ipairs(entry.required or {}) do
    if not (entry.mod == "sessions" and argument == "session_id") then
      return false
    end
  end
  return true
end

local function actions_index()
  local registry = thurbox.registry or {}
  local by_action, order = {}, {}
  for _, declared in ipairs(registry.actions or {}) do
    if declared.mod ~= NAME and not HIDDEN[declared.action] and runnable(declared) then
      local entry = {
        action = declared.action,
        desc = declared.desc or "",
        chord = (declared.chords or {})[1],
        owner = declared.mod,
      }
      by_action[declared.action] = entry
      order[#order + 1] = entry
    end
  end
  return by_action, order
end

local function sentence(words)
  return words:sub(1, 1):upper() .. words:sub(2)
end

local function action_item(entry, positions, label)
  local look = ACTION_GLYPHS[entry.action]
  return {
    kind = "action",
    key = entry.action,
    action = entry,
    label = label or sentence(entry.desc ~= "" and entry.desc or entry.action),
    positions = positions,
    glyph = look and look.glyph or "›",
    colour = look and theme.role(look.role) or theme.accent,
    hint = entry.chord or "",
  }
end

local function theme_item(choice, positions, label)
  return {
    kind = "theme",
    key = choice.name,
    theme = choice,
    label = label or (THEME_PREFIX .. choice.display_name),
    positions = positions,
    glyph = "◐",
    colour = theme.accent,
    hint = choice.name == (thurbox.theme and thurbox.theme.name) and "current" or "",
  }
end

local function heading(label)
  return { kind = "heading", label = label }
end

local function append(rows, title, items)
  if #items == 0 then
    return
  end
  rows[#rows + 1] = heading(title)
  for _, item in ipairs(items) do
    rows[#rows + 1] = item
  end
end

local function recent_rows(picks)
  local rows, seen, recent = {}, {}, {}
  local function keep(item)
    if item and not seen[item.kind .. item.key] then
      seen[item.kind .. item.key] = true
      recent[#recent + 1] = item
    end
  end
  local selected = store.selected and session_by_id(store.selected)
  if selected then
    keep(session_item(selected, "now"))
  end
  local blocked = 0
  for _, session in ipairs(thurbox.sessions or {}) do
    if session.status == "blocked" and blocked < NEEDS_YOU_SHOWN then
      blocked = blocked + 1
      keep(session_item(session, "needs you"))
    end
  end
  local by_action = actions_index()
  for _, pick in ipairs(picks or {}) do
    if pick.kind == "session" then
      local session = session_by_id(pick.key)
      keep(session and session_item(session, "recent"))
    elseif pick.kind == "action" and by_action[pick.key] then
      keep(action_item(by_action[pick.key]))
    end
  end
  local current = thurbox.theme or {}
  for _, choice in ipairs(current.choices or {}) do
    if choice.name == current.name then
      local item = theme_item(choice)
      item.hint = ui.chord("themes.open") or THEME_SCOPE .. " themes"
      keep(item)
    end
  end
  append(rows, "RECENT", recent)

  local suggested = {}
  for _, action in ipairs(SUGGESTED) do
    if by_action[action] and not seen["action" .. action] then
      suggested[#suggested + 1] = action_item(by_action[action])
    end
  end
  append(rows, "SUGGESTED", suggested)
  return rows
end

local function session_rows(needle)
  local found = {}
  for _, session in ipairs(thurbox.sessions or {}) do
    local score, positions, label =
      best_of(needle, { session.name or "", session.repo or "", session.branch or "" })
    if score then
      local item = session_item(session, nil, label == session.name and positions or nil)
      item.score = score
      found[#found + 1] = item
    end
  end
  return sorted(found)
end

local function action_rows(needle)
  local _, order = actions_index()
  local found = {}
  for _, entry in ipairs(order) do
    local label = sentence(entry.desc ~= "" and entry.desc or entry.action)
    local score, positions, matched = best_of(needle, { label, entry.action })
    if score then
      local item = action_item(entry, matched == label and positions or nil, label)
      item.score = score
      found[#found + 1] = item
    end
  end
  return sorted(found)
end

local function theme_rows(needle, kept)
  local found = {}
  for _, choice in ipairs((thurbox.theme and thurbox.theme.choices) or {}) do
    local label = THEME_PREFIX .. choice.display_name
    local score = best_of(needle, { choice.display_name, choice.name })
    if score then
      local item = theme_item(choice, nil, label)
      local on_name = needle ~= "" and fuzzy.match(needle, choice.display_name) or nil
      if on_name then
        local shifted = {}
        for i, at in ipairs(on_name) do
          shifted[i] = at + THEME_PREFIX_CHARS
        end
        item.positions = shifted
      end
      item.score = score + (choice.name == kept and 1 or 0)
      found[#found + 1] = item
    end
  end
  return sorted(found)
end

local function place_of(session)
  return session.place or session.host or "local"
end

local function host_rows(needle)
  local by_place, places = {}, {}
  for _, session in ipairs(thurbox.sessions or {}) do
    local place = place_of(session)
    local score, positions, label = best_of(needle, { session.name or "", place })
    if score then
      local item = session_item(session, nil, label == session.name and positions or nil)
      item.score = score
      if not by_place[place] then
        by_place[place] = {}
        places[#places + 1] = place
      end
      local found = by_place[place]
      found[#found + 1] = item
    end
  end
  table.sort(places, function(a, b)
    if (a == "local") ~= (b == "local") then
      return a == "local"
    end
    return a < b
  end)
  local rows = {}
  for _, place in ipairs(places) do
    append(rows, HOST_SCOPE .. " " .. place, sorted(by_place[place]))
  end
  return rows
end

local function key_groups()
  local registry = thurbox.registry or {}
  local by_owner, order = {}, {}
  for _, declared in ipairs(registry.actions or {}) do
    local chords = declared.chords or {}
    if #chords > 0 then
      local owner = declared.mod ~= "" and declared.mod or UNGROUPED
      if not by_owner[owner] then
        by_owner[owner] = {}
        order[#order + 1] = owner
      end
      table.insert(by_owner[owner], {
        action = declared.action,
        desc = declared.desc or "",
        chord = table.concat(chords, " "),
        owner = owner,
      })
    end
  end
  return order, by_owner
end

local function key_rows(needle)
  local order, by_group = key_groups()
  local rows = {}
  for _, group in ipairs(order) do
    local found = {}
    for index, entry in ipairs(by_group[group]) do
      local label = sentence(entry.desc ~= "" and entry.desc or entry.action)
      local score, positions, matched = best_of(needle, { label, entry.action, entry.chord, group })
      if score then
        local item = action_item(entry, matched == label and positions or nil, label)
        item.key = group .. ":" .. entry.action
        item.run = entry.action
        item.score = needle == "" and -index or score
        found[#found + 1] = item
      end
    end
    append(rows, group, needle == "" and found or sorted(found))
  end
  return rows
end

local function transcript_rows(needle)
  local answer = thurbox.search
  if
    not answer
    or answer.query ~= needle
    or answer.within
    or widgets.chars(needle) < TRANSCRIPT_MIN_CHARS
  then
    return {}
  end
  local found = {}
  for _, hit in ipairs(answer.hits or {}) do
    if #found >= TRANSCRIPT_ROWS then
      break
    end
    local session = session_by_id(hit.session)
    local owner = session and session.name or hit.session
    found[#found + 1] = {
      kind = "hit",
      key = hit.session .. (hit.shell and "#shell" or "") .. ":" .. tostring(hit.back),
      hit = hit,
      session = session,
      label = owner .. ": “" .. hit.text .. "”",
      glyph = "≡",
      colour = theme.info,
      hint = hit.shell and "shell" or "",
    }
  end
  return found
end

local function build(query, recent, kept_theme)
  local scope, needle = scope_of(query)
  local rows = {}
  if scope == "themes" then
    local themes = theme_rows(needle, kept_theme)
    append(rows, "THEMES · " .. #themes, themes)
  elseif scope == "actions" then
    append(rows, "ACTIONS", action_rows(needle))
  elseif scope == "hosts" then
    rows = host_rows(needle)
  elseif scope == "keys" then
    rows = key_rows(needle)
  elseif needle == "" then
    rows = recent_rows(recent)
  else
    append(rows, "SESSIONS", session_rows(needle))
    append(rows, "ACTIONS", action_rows(needle))
    append(rows, "TRANSCRIPTS", transcript_rows(needle))
  end
  return rows, scope
end

local memo = {}

local function rows_for(open)
  local t, query, selected = thurbox, open.field.value, store.selected
  if
    memo.query == query
    and rawequal(memo.sessions, t.sessions)
    and rawequal(memo.registry, t.registry)
    and rawequal(memo.theme, t.theme)
    and rawequal(memo.search, t.search)
    and memo.selected == selected
    and memo.recent == open.recent_serial
  then
    return memo.rows, memo.scope
  end
  memo.query, memo.sessions, memo.registry = query, t.sessions, t.registry
  memo.theme, memo.search, memo.selected = t.theme, t.search, selected
  memo.recent = open.recent_serial
  memo.rows, memo.scope = build(query, open.recent, open.theme_before)
  return memo.rows, memo.scope
end

local function selectable(rows)
  local picks = {}
  for index, row in ipairs(rows) do
    if row.kind ~= "heading" then
      picks[#picks + 1] = index
    end
  end
  return picks
end

local function current(open)
  local rows = rows_for(open)
  local picks = selectable(rows)
  local at = picks[widgets.clamp(open.cursor, #picks)]
  return at and rows[at] or nil, rows, picks
end

local function acts_for(session)
  local acts = {}
  local stopped = session_model.revival(session) ~= nil
  for _, act in ipairs(SESSION_ACTS) do
    local fits = (not act.stopped or stopped) and (not act.live or not stopped)
    if fits and (ui.chord(act.action) or ui.describe(act.action)) then
      acts[#acts + 1] = act
    end
  end
  return acts
end

local function preview_theme(open)
  local item = current(open)
  if item and item.kind == "theme" and open.previewed ~= item.key then
    open.previewed = item.key
    command("theme", { text = item.key, preview = true })
  end
end

local function ask_transcripts(open)
  local scope, needle = scope_of(open.field.value)
  local wanted = scope == "everything" and widgets.chars(needle) >= TRANSCRIPT_MIN_CHARS and needle
    or nil
  if wanted then
    store[WANT_CONTENT] = wanted
    store[WANT_SESSIONS] = nil
  elseif open.asked then
    store[WANT_CONTENT] = open.want_before
    store[WANT_SESSIONS] = open.within_before
  end
  open.asked = wanted ~= nil or nil
end

local function remember(open, kind, key)
  local kept = { { kind = kind, key = key } }
  for _, pick in ipairs(open.recent or {}) do
    if #kept >= RECENT_KEPT then
      break
    end
    if not (pick.kind == kind and pick.key == key) then
      kept[#kept + 1] = pick
    end
  end
  open.recent = kept
  open.recent_serial = (open.recent_serial or 0) + 1
end

local function close(open, keep_theme)
  if open.previewed ~= open.theme_before and not keep_theme then
    command("theme", { text = open.theme_before, preview = true })
  end
  if open.asked then
    store[WANT_CONTENT] = open.want_before
    store[WANT_SESSIONS] = open.within_before
  end
  for key in pairs(open) do
    if key ~= "recent" and key ~= "recent_serial" then
      open[key] = nil
    end
  end
end

local function opened(before)
  local open = before or {}
  open.open = true
  open.field = textinput.new("")
  open.cursor = 1
  open.theme_before = thurbox.theme and thurbox.theme.name
  open.previewed = open.theme_before
  open.want_before = store[WANT_CONTENT]
  open.within_before = store[WANT_SESSIONS]
  return open
end

local function set_query(open, value)
  textinput.set(open.field, value)
  open.cursor = 1
  ask_transcripts(open)
  preview_theme(open)
end

local function run_item(open, item)
  if item.kind == "session" then
    remember(open, "session", item.key)
    close(open)
    command("action", { text = "sessions.open", session = item.key })
  elseif item.kind == "hit" then
    remember(open, "session", item.hit.session)
    close(open)
    local surface = item.hit.session .. (item.hit.shell and "#shell" or "")
    store[REVEAL] = surface
      .. " "
      .. math.floor(item.hit.scroll or 0)
      .. " "
      .. math.floor(item.hit.row or 0)
    command("action", { text = "sessions.open", session = item.hit.session })
    command("action", { text = REVEAL })
  elseif item.kind == "theme" then
    if open.field.value:sub(1, 1) ~= THEME_SCOPE then
      set_query(open, THEME_SCOPE)
      return
    end
    command("theme", { text = item.key })
    close(open, true)
  elseif item.kind == "action" then
    local action = item.run or item.key
    remember(open, "action", action)
    close(open)
    command("action", { text = action })
  end
end

local function run_act(open)
  local session = session_by_id(open.acting)
  if not session then
    open.acting = nil
    return
  end
  local acts = acts_for(session)
  local act = acts[widgets.clamp(open.act_cursor, #acts)]
  if not act then
    return
  end
  remember(open, "session", session.id)
  close(open)
  command("action", { text = act.action, session = session.id })
end

local function spans_of(item, width, selected)
  local base = { fg = theme.text, bold = selected or nil }
  local hit = { fg = theme.accent_bright or theme.accent, bold = true }
  local hint = item.hint or ""
  local hint_cols = widgets.len(hint)
  local hint_room = hint_cols > 0 and hint_cols + HINT_GAP_COLS or 0
  local label_cols = math.max(1, width - GUTTER_COLS - RIGHT_MARGIN_COLS - hint_room)
  local label = widgets.truncate(item.label, label_cols)
  local spans = {
    { text = selected and "▌" or " ", style = { fg = theme.accent } },
    { text = " " .. (item.glyph or " ") .. " ", style = { fg = item.colour, bold = true } },
  }
  local positions = label == item.label and item.positions or nil
  for _, span in ipairs(fuzzy.spans(label, positions, base, hit)) do
    spans[#spans + 1] = span
  end
  local used = GUTTER_COLS + widgets.len(label)
  if hint_cols > 0 then
    spans[#spans + 1] =
      { text = string.rep(" ", math.max(1, width - used - hint_cols - RIGHT_MARGIN_COLS)) }
    spans[#spans + 1] = { text = hint, style = { fg = theme.muted } }
  end
  return spans
end

local function line(spans, style)
  ---@type thurbox.TextNode
  local node = { type = "text", len = 1, text = { spans }, style = style }
  return node
end

local function graded(spans, width)
  local from = theme.tint(theme.accent, GRADIENT_FROM)
  if not from then
    return line(spans, selection_band())
  end
  local function bg_at(col)
    local step = math.min(GRADIENT_STEPS - 1, math.floor(col * GRADIENT_STEPS / math.max(1, width)))
    local share = GRADIENT_FROM - (GRADIENT_FROM - GRADIENT_TO) * step / (GRADIENT_STEPS - 1)
    return theme.tint(theme.accent, share)
  end
  local out, col = {}, 0
  local function push(text, style, bg)
    local last = out[#out]
    if last and last.style.bg == bg and last.source == style then
      last.text = last.text .. text
    else
      local painted = {}
      for key, value in pairs(style or {}) do
        painted[key] = value
      end
      painted.bg = bg
      out[#out + 1] = { text = text, style = painted, source = style }
    end
  end
  for _, span in ipairs(spans) do
    for _, code in utf8.codes(span.text) do
      local char = utf8.char(code)
      push(char, span.style, bg_at(col))
      col = col + widgets.len(char)
    end
  end
  while col < width do
    push(" ", nil, bg_at(col))
    col = col + 1
  end
  for _, span in ipairs(out) do
    span.source = nil
  end
  return line(out)
end

local function row_id(row)
  return ROW_ID .. row.kind .. ":" .. tostring(row.key)
end

local function pickable(id, spans, width, selected)
  local node
  if selected then
    node = graded(spans, width)
  else
    node = line(spans, hover.id(id) and hover.row_style() or nil)
  end
  node.id = id
  return node
end

local function heading_line(label)
  return line({ { text = "  " .. label, style = { fg = theme.secondary, bold = true } } })
end

local function list_rows(rows, picks, cursor, width, height)
  local at = picks[widgets.clamp(cursor, #picks)] or 1
  local first, last = widgets.window(#rows, height, at)
  local children = {}
  for index = first, last do
    local row = rows[index]
    if row.kind == "heading" then
      children[#children + 1] = heading_line(row.label)
    else
      children[#children + 1] =
        pickable(row_id(row), spans_of(row, width, index == at), width, index == at)
    end
  end
  if #rows == 0 then
    children[1] = line({ { text = "  nothing matches", style = { fg = theme.muted } } })
  end
  children[#children + 1] = { type = "text", fill = 1, text = "" }
  return children
end

local function pair(label, value, colour)
  return line({
    { text = widgets.pad(label, LABEL_COLS), style = { fg = theme.muted } },
    {
      text = widgets.truncate(value or "", PREVIEW_COLS - LABEL_COLS),
      style = { fg = colour or theme.text },
    },
  })
end

local function where_on_disk(session)
  local parts = {}
  for _, part in ipairs({ session.repo, session.branch }) do
    if part and part ~= "" then
      parts[#parts + 1] = part
    end
  end
  return table.concat(parts, " · ")
end

local function agent_metrics(session)
  local metrics = thurbox.metrics and thurbox.metrics.sessions
  local entry = metrics and metrics[session.id]
  return entry and entry.agent or {}
end

local function gauge(percent, width)
  local cols = math.max(1, width - GAUGE_SUFFIX_COLS)
  local share = math.max(0, math.min(100, percent)) / 100
  local eighths = math.floor(share * cols * 8 + 0.5)
  local full = math.floor(eighths / 8)
  local part = EIGHTHS[eighths % 8]
  local filled = string.rep("█", full) .. (part or "")
  local rest = cols - full - (part and 1 or 0)
  return line({
    { text = filled, style = { fg = theme.info } },
    {
      text = string.rep("█", rest),
      style = { fg = theme.tint(theme.info, TRACK_TINT) or theme.border },
    },
    { text = string.format("%4d%%", math.floor(percent + 0.5)), style = { fg = theme.text } },
  })
end

local function age(ms)
  local minutes = math.floor(ms / MS_PER_MINUTE)
  if minutes < MINUTES_PER_HOUR then
    return minutes .. "m"
  end
  return math.floor(minutes / MINUTES_PER_HOUR) .. "h" .. (minutes % MINUTES_PER_HOUR) .. "m"
end

local function agent_line(session, reported)
  local parts = {}
  local agent = session.agent and session.agent:match("[^/\\]+$")
  for _, part in ipairs({
    reported.model or agent,
    reported.duration_ms and age(reported.duration_ms),
    reported.cost_usd and string.format("$%.2f", reported.cost_usd),
  }) do
    if part and part ~= "" then
      parts[#parts + 1] = part
    end
  end
  return table.concat(parts, " · ")
end

local function session_preview(session, width)
  local status = ui.session_status(session, 0)
  local git = session.git
  local rows = {
    line({
      { text = status.glyph .. " ", style = { fg = status.color } },
      {
        text = widgets.truncate(session.name or "", width - GLYPH_COLS),
        style = { fg = status.color, bold = true },
      },
    }),
    line({
      {
        text = widgets.truncate(where_on_disk(session), width),
        style = { fg = theme.branch },
      },
    }),
    line({}),
    pair("State", session_model.state_text(session) or session.status, status.color),
  }
  if git then
    rows[#rows + 1] = line({
      { text = widgets.pad("Diff", LABEL_COLS), style = { fg = theme.muted } },
      { text = "+" .. tostring(git.added or 0), style = { fg = theme.ok } },
      { text = " −" .. tostring(git.removed or 0), style = { fg = theme.bad } },
    })
  end
  rows[#rows + 1] = pair("Where", place_of(session))
  local reported = agent_metrics(session)
  if reported.context_used_percent then
    rows[#rows + 1] = line({})
    rows[#rows + 1] = line({ { text = "Context", style = { fg = theme.muted } } })
    rows[#rows + 1] = gauge(reported.context_used_percent, width)
  end
  if session.activity or session.notification then
    rows[#rows + 1] = line({})
    rows[#rows + 1] = line({ { text = "Now", style = { fg = theme.muted } } })
    rows[#rows + 1] = line({
      {
        text = widgets.truncate(session.notification or session.activity, width),
        style = { fg = theme.text },
      },
    })
  end
  local about = agent_line(session, reported)
  if about ~= "" then
    rows[#rows + 1] = line({})
    rows[#rows + 1] =
      line({ { text = widgets.truncate(about, width), style = { fg = theme.secondary } } })
  end
  return rows
end

local function theme_preview(choice)
  local swatch = {}
  for _, role in ipairs(SWATCHES) do
    swatch[#swatch + 1] = { text = "██", style = { fg = theme.role(role) } }
    swatch[#swatch + 1] = { text = " " }
  end
  local rows = {
    line({ { text = "Live preview", style = { fg = theme.muted } } }),
    line({ { text = choice.display_name, style = { fg = theme.text, bold = true } } }),
    line({}),
    line(swatch),
    line({}),
  }
  for _, name in ipairs(SWATCH_STATES) do
    local status = theme.status(name)
    rows[#rows + 1] =
      line({ { text = status.glyph .. " " .. name, style = { fg = status.color } } })
  end
  return rows
end

local function action_preview(entry, width)
  return {
    line({
      { text = widgets.truncate(entry.desc, width), style = { fg = theme.text, bold = true } },
    }),
    line({}),
    pair("Key", entry.chord or "none — run it from here", theme.hint),
    pair("From", entry.owner),
    pair("Action", entry.action),
  }
end

local function hit_preview(item, width)
  local hit = item.hit
  local rows = {
    pair("In", item.session and item.session.name or hit.session),
    pair("Pane", hit.shell and "shell" or "agent"),
    line({}),
  }
  rows[#rows + 1] = line(
    fuzzy.spans(
      widgets.truncate(hit.text, width),
      hit.positions,
      { fg = theme.secondary },
      { fg = theme.accent, bold = true }
    )
  )
  return rows
end

local function acts_panel(session, cursor, width)
  local acts = acts_for(session)
  local at = widgets.clamp(cursor, #acts)
  local rows = {
    line({
      {
        text = widgets.truncate("Act on " .. (session.name or ""), width),
        style = { fg = theme.accent, bold = true },
      },
    }),
    line({}),
  }
  for index, act in ipairs(acts) do
    local chord = ui.chord(act.action) or ""
    local spans = spans_of(
      { label = act.label, glyph = act.glyph, colour = theme.role(act.role), hint = chord },
      width,
      index == at
    )
    rows[#rows + 1] = pickable(ACT_ID .. act.action, spans, width, index == at)
  end
  return rows
end

local function preview_of(item, width)
  if not item then
    return {}
  end
  if item.kind == "session" then
    return session_preview(item.session, width)
  elseif item.kind == "theme" then
    return theme_preview(item.theme)
  elseif item.kind == "action" then
    return action_preview(item.action, width)
  elseif item.kind == "hit" then
    return hit_preview(item, width)
  end
  return {}
end

local function chips()
  local spans = {}
  local fill = theme.tint(theme.secondary, PILL_TINT) or theme.role("selection_bg")
  for _, chip in ipairs({
    ACTION_SCOPE .. " actions",
    KEYS_SCOPE .. " keys",
    HOST_SCOPE .. " hosts",
    THEME_SCOPE .. " themes",
  }) do
    spans[#spans + 1] = {
      text = " " .. chip .. " ",
      style = { fg = theme.secondary, bg = fill },
      id = CHIP_ID .. chip:sub(1, 1),
    }
    spans[#spans + 1] = { text = " " }
  end
  return spans
end

local function footer(scope, acting)
  local spans = {}
  local up, down = ui.chord(PREVIOUS), ui.chord(NEXT)
  local move_keys = ARROWS[up] and ARROWS[down] and ARROWS[up] .. ARROWS[down] or down
  local hints = {
    { move_keys, "move" },
    { ui.chord(RUN), "run" },
    { ui.chord(ACTS), acting and "back" or "actions" },
    { ui.chord(CLOSE), acting and "back" or "close" },
  }
  local fill = theme.tint(theme.accent, PILL_TINT) or theme.role("selection_bg")
  spans[#spans + 1] = { text = " " }
  for _, hint in ipairs(hints) do
    if hint[1] then
      spans[#spans + 1] =
        { text = " " .. hint[1] .. " ", style = { fg = theme.accent, bg = fill, bold = true } }
      spans[#spans + 1] = { text = " " .. hint[2] .. "   ", style = { fg = theme.secondary } }
    end
  end
  return spans, "scope: " .. scope .. " "
end

local function query_row(open, acting, inner)
  local chip_spans = chips()
  local chip_cols = 0
  for _, span in ipairs(chip_spans) do
    chip_cols = chip_cols + widgets.len(span.text)
  end
  if inner - PROMPT_COLS - chip_cols < MIN_QUERY_COLS then
    chip_spans, chip_cols = {}, 0
  end
  return {
    type = "box",
    axis = "horizontal",
    len = 1,
    children = {
      {
        type = "text",
        len = PROMPT_COLS,
        text = { { { text = PROMPT, style = { fg = theme.accent, bold = true } } } },
      },
      {
        type = "input",
        fill = 1,
        value = open.field.value,
        cursor = open.field.cursor,
        placeholder = "Jump, run or switch…",
        focused = not acting,
        style = { fg = theme.text },
      },
      { type = "text", len = chip_cols, text = { chip_spans } },
    },
  }
end

local function footer_row(scope, acting)
  local hint_spans, scope_label = footer(scope, acting)
  return {
    type = "box",
    axis = "horizontal",
    len = 1,
    children = {
      { type = "text", fill = 1, text = { hint_spans } },
      {
        type = "text",
        len = widgets.len(scope_label),
        text = { { { text = scope_label, style = { fg = theme.muted } } } },
      },
    },
  }
end

local function body_row(open, acting, list_cols, preview_cols, body_rows)
  local item, rows, picks = current(open)
  local list = acting and preview_cols == 0 and acts_panel(acting, open.act_cursor, list_cols)
    or list_rows(rows, picks, open.cursor, list_cols, body_rows)
  local body = { { type = "box", len = list_cols, children = list } }
  if preview_cols > 0 then
    local side = acting and acts_panel(acting, open.act_cursor, preview_cols)
      or preview_of(item, preview_cols)
    local rule = {}
    for _ = 1, body_rows do
      rule[#rule + 1] = { { text = " │ ", style = { fg = theme.border } } }
    end
    body[#body + 1] = { type = "text", len = RULE_COLS, text = rule }
    side[#side + 1] = { type = "text", fill = 1, text = "" }
    body[#body + 1] = { type = "box", len = preview_cols, children = side }
  end
  return { type = "box", axis = "horizontal", fill = 1, children = body }
end

local function view(ctx, open)
  local cols = math.min(MAX_COLS, math.max(MIN_COLS, ctx.width - SCREEN_MARGIN_COLS))
  local rows = math.min(MAX_ROWS, math.max(MIN_ROWS, ctx.height - SCREEN_MARGIN_ROWS))
  local inner = cols - BORDER
  local preview_cols = inner >= PREVIEW_MIN_INNER and PREVIEW_COLS or 0
  local list_cols = inner - (preview_cols > 0 and preview_cols + RULE_COLS or 0)
  local acting = open.acting and session_by_id(open.acting) or nil
  local _, scope = rows_for(open)
  local rule = line({ { text = string.rep("─", inner), style = { fg = theme.border } } })
  return {
    float = { cols = cols, rows = rows, dim = true, shadow = true },
    type = "box",
    frame = {
      title = { { text = " Command palette ", style = { fg = theme.accent, bold = true } } },
      borders = "all",
      border_type = "rounded",
      border_style = { fg = theme.accent, bg = theme.role("modal_dim_bg") },
      style = { bg = theme.role("modal_bg") },
    },
    children = {
      query_row(open, acting, inner),
      rule,
      body_row(open, acting, list_cols, preview_cols, rows - BORDER - CHROME_ROWS),
      rule,
      footer_row(scope, acting),
    },
  }
end

local function wrapped(at, step, count)
  if count < 1 then
    return 1
  end
  return (at - 1 + step) % count + 1
end

local function move(open, step)
  if open.acting then
    local session = session_by_id(open.acting)
    local count = session and #acts_for(session) or 0
    open.act_cursor = wrapped(widgets.clamp(open.act_cursor or 1, count), step, count)
    return
  end
  local _, _, picks = current(open)
  open.cursor = wrapped(widgets.clamp(open.cursor, #picks), step, #picks)
  preview_theme(open)
end

return {
  name = NAME,
  slot = "float",
  order = 66,
  floats = true,
  palette = true,
  pure = true,
  focusable = false,
  capabilities = { "sessions" },

  ui_state = function()
    local open = state.palette
    return { open = open ~= nil and open.open == true }
  end,

  commands = {
    {
      action = OPEN_KEYS,
      desc = "list every key, by the mod or the kernel that declares it",
    },
  },

  keys = {
    { key = "down", action = NEXT, desc = "next item", group = "Command palette" },
    { key = "up", action = PREVIOUS, desc = "previous item", group = "Command palette" },
    { key = "enter", action = RUN, desc = "run or open the item", group = "Command palette" },
    {
      key = "tab",
      action = ACTS,
      desc = "act on a session without opening it",
      group = "Command palette",
    },
    { key = "esc", action = CLOSE, desc = "back, then close", group = "Command palette" },
  },

  render = function(ctx)
    local open = state.palette
    if not open or not open.open then
      return { type = "text", text = "" }
    end
    return view(ctx, open)
  end,

  on_action = function(action)
    local open = state.palette
    if action == OPEN_KEYS then
      if not (open and open.open) then
        open = opened(open)
      end
      set_query(open, KEYS_SCOPE)
      state.palette = open
      return true
    end
    if action == OPEN then
      if open and open.open then
        close(open)
      else
        open = opened(open)
      end
      state.palette = open
      return true
    end
    if not open or not open.open then
      return false
    end
    if action == NEXT then
      move(open, 1)
    elseif action == PREVIOUS then
      move(open, -1)
    elseif action == RUN then
      if open.acting then
        run_act(open)
      else
        local item = current(open)
        if item then
          run_item(open, item)
        end
      end
    elseif action == ACTS then
      if open.acting then
        open.acting = nil
      else
        local item = current(open)
        if item and item.kind == "session" then
          open.acting, open.act_cursor = item.key, 1
        end
      end
    elseif action == CLOSE then
      if open.acting then
        open.acting = nil
      else
        close(open)
      end
    else
      return false
    end
    state.palette = open
    return true
  end,

  on_click = function(hit)
    local open = state.palette
    if not (open and open.open and hit.id) then
      return false
    end
    local scope = hit.id:match("^" .. CHIP_ID .. "(.)$")
    local row = hit.id:sub(1, #ROW_ID) == ROW_ID and hit.id or nil
    local act = hit.id:sub(1, #ACT_ID) == ACT_ID and hit.id:sub(#ACT_ID + 1) or nil
    if scope then
      open.acting = nil
      set_query(open, scope)
    elseif act and open.acting then
      local session = session_by_id(open.acting)
      for index, candidate in ipairs(session and acts_for(session) or {}) do
        if candidate.action == act then
          open.act_cursor = index
          if hit.clicks == 2 then
            run_act(open)
          end
          break
        end
      end
    elseif row and not open.acting then
      local _, rows, picks = current(open)
      for pick, index in ipairs(picks) do
        if row_id(rows[index]) == row then
          open.cursor = pick
          preview_theme(open)
          if hit.clicks == 2 then
            run_item(open, current(open))
          end
          break
        end
      end
    else
      return false
    end
    state.palette = open
    return true
  end,

  on_key = function(key)
    local open = state.palette
    if not open or not open.open then
      return false
    end
    if open.acting then
      return true
    end
    local before = open.field.value
    if textinput.key(open.field, key) then
      if open.field.value ~= before then
        open.cursor = 1
        ask_transcripts(open)
        preview_theme(open)
      end
      state.palette = open
    end
    return true
  end,
}
