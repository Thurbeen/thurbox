local ui = require("lib.ui")

local zen = {}

zen.OWNER = "zen-rail"
zen.RAIL_COLS = 5

local NEEDS_YOU = { blocked = true, done = true, failed = true, unreachable = true }

local ordered_cache = {}

local function before(a, b)
  local x, y = a.display_order or math.huge, b.display_order or math.huge
  if x ~= y then
    return x < y
  end
  return (a.name or "") < (b.name or "")
end

function zen.ordered()
  local sessions = (thurbox and thurbox.sessions) or {}
  if rawequal(sessions, ordered_cache.src) then
    return ordered_cache.list
  end
  local list = {}
  for index, session in ipairs(sessions) do
    list[index] = session
  end
  table.sort(list, before)
  local at = {}
  for index, session in ipairs(list) do
    at[session.id] = index
  end
  ordered_cache.src, ordered_cache.list, ordered_cache.at = sessions, list, at
  return list
end

function zen.find(id)
  local list = zen.ordered()
  local index = ordered_cache.at[id]
  return index and list[index] or nil, index
end

function zen.after(id, step, wanted)
  local list = zen.ordered()
  if #list == 0 then
    return nil
  end
  local _, at = zen.find(id)
  at = at or 0
  for offset = 1, #list do
    local session = list[(at + step * offset - 1) % #list + 1]
    if not wanted or wanted(session) then
      return session
    end
  end
  return nil
end

function zen.next_needing_you(from)
  return zen.after(from, 1, function(session)
    return session.id ~= from and NEEDS_YOU[session.status] == true
  end)
end

function zen.key(action)
  local chord = ui.chord(action)
  return chord and ui.short_chord(chord) or action
end

function zen.announcement(payload)
  local name = payload.name or "a session"
  if payload.to == "blocked" then
    return { text = name .. " needs you · " .. zen.key("zen_rail.jump") .. " jumps there" }
  end
  if payload.to == "done" then
    return {
      text = name .. " finished · " .. zen.key("zen_rail.jump") .. " jumps there",
      level = "success",
    }
  end
  return nil
end

return zen
