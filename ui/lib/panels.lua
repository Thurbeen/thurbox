local panels = {}

local KEY = "panels."

local OPEN_AT_START = { sessions = true }

function panels.shown(name)
  local stored = store[KEY .. name]
  if stored == nil then
    return OPEN_AT_START[name] == true
  end
  return stored == true
end

function panels.show(name)
  store[KEY .. name] = true
end

function panels.hide(name)
  store[KEY .. name] = false
end

local GONE = { failed = true, removed = true, disabled = true }

local function running(owner)
  for _, row in ipairs((thurbox and thurbox.mods) or {}) do
    if row.name == owner and not GONE[row.state] then
      return true
    end
  end
  return false
end

function panels.cols(name)
  local claim = store[KEY .. name .. ".cols"]
  if type(claim) ~= "table" or type(claim.cols) ~= "number" or claim.cols < 1 then
    return nil
  end
  if not running(claim.by) then
    return nil
  end
  return math.floor(claim.cols)
end

function panels.set_cols(name, cols, owner)
  store[KEY .. name .. ".cols"] = cols and { cols = cols, by = owner } or nil
end

function panels.toggle(name)
  local now = not panels.shown(name)
  store[KEY .. name] = now
  return now
end

return panels
