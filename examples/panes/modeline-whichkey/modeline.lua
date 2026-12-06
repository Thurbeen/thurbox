local theme = require("lib.theme")
local ui = require("lib.ui")

local LEADER_ACTION = "whichkey.open"
local STATE_ORDER = {
  "working",
  "running",
  "blocked",
  "done",
  "background",
  "idle",
  "stopped",
  "failed",
  "unreachable",
  "uncovered",
  "unreported",
}
local GAP = "  "

local function selected_session()
  local id = store.selected
  for _, session in ipairs(thurbox.sessions or {}) do
    if session.id == id then
      return session
    end
  end
  return nil
end

local function chord_so_far()
  local chord = store["whichkey.chord"]
  if type(chord) ~= "table" then
    return nil
  end
  local leader = ui.chord(LEADER_ACTION)
  local typed = { leader and ui.short_chord(leader) or "leader" }
  for _, letter in ipairs(chord) do
    typed[#typed + 1] = letter
  end
  return table.concat(typed, " ")
end

local function segment(label, fg, bg)
  return { text = " " .. label .. " ", style = { fg = fg, bg = bg, bold = true } }
end

local function mode_segment(chord)
  if chord then
    return segment("LEADER", theme.role("inverted_fg"), theme.warn)
  end
  return segment("NORMAL", theme.role("inverted_fg"), theme.accent)
end

local function place_spans(session)
  local spans = {
    segment(
      "⌂ " .. (session.place or session.host or "local"),
      theme.text,
      theme.role("selection_bg")
    ),
  }
  if session.repo then
    spans[#spans + 1] = { text = " " .. session.repo, style = { fg = theme.secondary } }
  end
  if session.branch then
    spans[#spans + 1] = { text = " on ", style = { fg = theme.muted } }
    spans[#spans + 1] = { text = session.branch, style = { fg = theme.branch, bold = true } }
  end
  local git = session.git
  if git then
    spans[#spans + 1] =
      { text = GAP .. "+" .. git.insertions, style = { fg = theme.role("diff_added") } }
    spans[#spans + 1] =
      { text = " −" .. git.deletions, style = { fg = theme.role("diff_removed") } }
  end
  return spans
end

local function state_spans()
  local counts = {}
  for _, session in ipairs(thurbox.sessions or {}) do
    counts[session.status] = (counts[session.status] or 0) + 1
  end
  local spans = {}
  for _, status in ipairs(STATE_ORDER) do
    if counts[status] then
      local spec = theme.status(status)
      spans[#spans + 1] = {
        text = GAP .. spec.glyph .. " " .. counts[status],
        style = { fg = spec.color, bold = true },
      }
    end
  end
  return spans
end

local function context_spans(session)
  local metrics = session and thurbox.metrics.sessions[session.id]
  local percent = metrics and metrics.agent and metrics.agent.context_used_percent
  if not percent then
    return {}
  end
  return {
    {
      text = string.format("%sctx %d%%", GAP, math.floor(percent + 0.5)),
      style = { fg = theme.info },
    },
  }
end

local function width_of(spans)
  local total = 0
  for _, span in ipairs(spans) do
    total = total + text.width(span.text)
  end
  return total
end

local function append(into, spans)
  for _, span in ipairs(spans) do
    into[#into + 1] = span
  end
end

local function left_spans(session, chord)
  local spans = { mode_segment(chord) }
  if session then
    append(spans, place_spans(session))
  else
    spans[#spans + 1] = { text = " no session selected", style = { fg = theme.muted } }
  end
  if chord then
    spans[#spans + 1] = { text = GAP }
    spans[#spans + 1] = segment(chord, theme.role("inverted_fg"), theme.warn)
  end
  return spans
end

local function right_spans(session)
  local spans = state_spans()
  append(spans, context_spans(session))
  spans[#spans + 1] = { text = " " }
  return spans
end

return {
  name = "modeline-whichkey",
  slot = "modeline",
  strip = true,
  pure = true,

  render = function(ctx)
    local session = selected_session()
    local left = left_spans(session, chord_so_far())
    local right = right_spans(session)
    local spare = ctx.width - width_of(left) - width_of(right)
    local line = {}
    append(line, left)
    if spare >= 0 then
      line[#line + 1] = { text = string.rep(" ", spare) }
      append(line, right)
    end
    return { type = "text", style = { bg = theme.role("modal_bg") }, text = { line } }
  end,
}
