local theme = require("lib.theme")
local ui = require("lib.ui")

local LEADER_ACTION = "whichkey.open"
local CHORD = "whichkey.chord"
local SPARE_LETTERS = "abcdefghijklmnopqrstuvwxyz0123456789"
local MAX_COLUMNS = 4
local MIN_CELL_WIDTH = 26
local ARROW = " → "
local CELL_GAP = "  "
local BORDER_ROWS = 2
local MODELINE_AND_FOOTER_ROWS = 2
local HINT = "esc close · ⌫ up a level · from the key registry, so rebinds show here"

local function letter_candidates(label)
  local lower = string.lower(label)
  local initials = {}
  for initial in string.gmatch(lower, "%f[%w]%w") do
    initials[#initials + 1] = initial
  end
  return table.concat(initials) .. lower .. SPARE_LETTERS
end

local function pick_letter(label, taken)
  for letter in string.gmatch(letter_candidates(label), "%w") do
    if not taken[letter] then
      taken[letter] = true
      return letter
    end
  end
  return nil
end

local function collect_actions(registry)
  local by_group, seen = {}, {}
  local function add(group, action, desc)
    if seen[action] or action == LEADER_ACTION then
      return
    end
    seen[action] = true
    by_group[group] = by_group[group] or {}
    table.insert(by_group[group], { action = action, label = desc ~= "" and desc or action })
  end
  for _, binding in ipairs(registry.keys or {}) do
    add(binding.group, binding.action, binding.desc)
  end
  for _, command in ipairs(registry.commands or {}) do
    add(command.mod, command.action, command.desc)
  end
  return by_group
end

local function group_order(registry, by_group)
  local order, listed = {}, {}
  for _, name in ipairs(registry.sections or {}) do
    if by_group[name] and not listed[name] then
      listed[name] = true
      order[#order + 1] = name
    end
  end
  local rest = {}
  for name in pairs(by_group) do
    if not listed[name] then
      rest[#rest + 1] = name
    end
  end
  table.sort(rest)
  for _, name in ipairs(rest) do
    order[#order + 1] = name
  end
  return order
end

local function lettered(entries)
  local taken, out = {}, {}
  for _, entry in ipairs(entries) do
    local letter = pick_letter(entry.label, taken)
    if letter then
      entry.letter = letter
      out[#out + 1] = entry
    end
  end
  return out
end

local function build_tree(registry)
  local by_group = collect_actions(registry)
  local groups = {}
  for _, name in ipairs(group_order(registry, by_group)) do
    groups[#groups + 1] = { label = name, children = lettered(by_group[name]) }
  end
  return { label = "", children = lettered(groups) }
end

local tree_cache = { src = nil, tree = nil }

local function tree()
  local registry = thurbox.registry
  if not rawequal(registry, tree_cache.src) then
    tree_cache.src = registry
    tree_cache.tree = build_tree(registry)
  end
  return tree_cache.tree
end

local function chord()
  local typed = store[CHORD]
  if type(typed) ~= "table" then
    return nil
  end
  return typed
end

local function find(level, letter)
  for _, entry in ipairs(level.children) do
    if entry.letter == letter then
      return entry
    end
  end
  return nil
end

local function level_at(typed)
  local level = tree()
  local path = {}
  for _, letter in ipairs(typed) do
    local next_level = find(level, letter)
    if not (next_level and next_level.children) then
      return level, path
    end
    level = next_level
    path[#path + 1] = level.label
  end
  return level, path
end

local function close()
  store[CHORD] = nil
end

local function choose(typed, letter)
  local level = level_at(typed)
  local entry = find(level, letter)
  if not entry then
    return
  end
  if entry.children then
    local deeper = { table.unpack(typed) }
    deeper[#deeper + 1] = letter
    store[CHORD] = deeper
    return
  end
  close()
  command("action", { text = entry.action })
end

local function entry_label(entry)
  if entry.children then
    return "+" .. entry.label
  end
  return entry.label
end

local function entry_cell(entry, width)
  local chord_of = not entry.children and ui.chord(entry.action)
  local hint = chord_of and (" " .. ui.short_chord(chord_of)) or ""
  local chip = " " .. entry.letter .. " "
  local fixed = text.width(chip) + text.width(ARROW) + text.width(hint) + text.width(CELL_GAP)
  local label_width = math.max(1, width - fixed)
  local label = text.pad(text.truncate(entry_label(entry), label_width), label_width)
  local label_style = entry.children and { fg = theme.info, bold = true } or { fg = theme.text }
  return {
    {
      text = chip,
      style = { fg = theme.warn, bg = theme.role("selection_bg"), bold = true },
    },
    { text = ARROW, style = { fg = theme.muted } },
    { text = label, style = label_style },
    { text = hint .. CELL_GAP, style = { fg = theme.hint } },
  }
end

local function grid(entries, columns, cell_width)
  local rows = math.ceil(#entries / columns)
  local lines = {}
  for row = 1, rows do
    local line = { { text = " " } }
    for column = 0, columns - 1 do
      local entry = entries[column * rows + row]
      if entry then
        for _, span in ipairs(entry_cell(entry, cell_width)) do
          line[#line + 1] = span
        end
      end
    end
    lines[#lines + 1] = line
  end
  return lines
end

local function title(path)
  local leader = ui.chord(LEADER_ACTION)
  local crumbs = { leader and ui.short_chord(leader) or "leader" }
  for _, label in ipairs(path) do
    crumbs[#crumbs + 1] = label
  end
  return " " .. table.concat(crumbs, " › ") .. " "
end

return {
  name = "whichkey",
  slot = "float",
  floats = true,
  focusable = false,
  pure = true,

  keys = {
    {
      key = "alt+space",
      action = LEADER_ACTION,
      desc = "which-key: show the next keys",
      scope = "global",
    },
  },

  render = function(ctx)
    local typed = chord()
    if not typed then
      return { type = "text", text = "" }
    end
    local level, path = level_at(typed)
    local inner = ctx.width - 2
    local fitting = math.floor((inner - 1) / MIN_CELL_WIDTH)
    local columns = math.max(1, math.min(MAX_COLUMNS, fitting, #level.children))
    local cell_width = math.floor((inner - 1) / columns)
    local lines = grid(level.children, columns, cell_width)
    lines[#lines + 1] = {}
    lines[#lines + 1] = {
      {
        text = text.pad(text.truncate(HINT, inner - 1), inner - 1, "right"),
        style = { fg = theme.muted },
      },
    }
    local rows = #lines + BORDER_ROWS
    local reserved = MODELINE_AND_FOOTER_ROWS + (thurbox.chrome.status_rows or 0)
    return {
      float = {
        at = { x = 0, y = math.max(0, ctx.height - rows - reserved) },
        cols = ctx.width,
        rows = rows,
      },
      type = "text",
      frame = {
        borders = "all",
        title = { { text = title(path), style = { fg = theme.warn, bold = true } } },
        border_style = { fg = theme.warn },
        style = { bg = theme.role("modal_bg") },
      },
      text = lines,
    }
  end,

  on_action = function(action)
    if action ~= LEADER_ACTION then
      return false
    end
    if chord() then
      close()
    else
      store[CHORD] = {}
    end
    return true
  end,

  on_key = function(key)
    local typed = chord()
    if not typed then
      return false
    end
    if key.key == "esc" then
      close()
    elseif key.key == "backspace" then
      if #typed == 0 then
        close()
      else
        table.remove(typed)
        store[CHORD] = typed
      end
    elseif key.char and not key.ctrl and not key.alt then
      choose(typed, string.lower(key.char))
    end
    return true
  end,

  on_outside = function(_)
    close()
    return true
  end,
}
