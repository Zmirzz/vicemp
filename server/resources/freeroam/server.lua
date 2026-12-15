-- freeroam: the example gamemode that ships with ViceMP.
--
-- A sandbox in the spirit of the classic multiplayer "freeroam / stunt" servers: no goals, no
-- money, no levels. Players move around, teleport to named places and to each other, keep a
-- spot to come back to, take any weapon, opt out of fights, and change the time and weather.
--
-- It is written to be read and copied. Each section below shows one part of the API
-- (docs/scripting.md):
--
--   1. Settings        vicemp.config (resource.toml's [config])
--   2. Helpers         vicemp.player, vicemp.players, vicemp.sendMessage, vicemp.time
--   3. Places          vicemp.store (kept across restarts), vicemp.json
--   4. Player state    playerJoin / playerLeave
--   5. Combat          playerHit (veto), playerDeath
--   6. Commands        vicemp.playerCommand (/help, /go, /goto, /weapon, ...)
--   7. Console         vicemp.command (loc add / remove / list, weapons test)
--   8. For others      vicemp.export, vicemp.emit
--
-- Start it with `start freeroam` at the server console, or add "freeroam" to [resources] start
-- in server.toml. Vehicles are not in ViceMP yet (COMPATIBILITY.md §3): when they are, vehicle
-- spawning belongs here, next to /weapon.

------------------------------------------------------------------------------------------------
-- 1. Settings
------------------------------------------------------------------------------------------------

-- vicemp.config is read-only. Copy each value with a default, so a resource.toml that leaves a
-- key out still works.
local cfg = vicemp.config
local function setting(key, default)
    local v = cfg[key]
    if v == nil then return default end
    if type(v) ~= type(default) then
        error(("config %s should be a %s, not a %s"):format(key, type(default), type(v)))
    end
    return v
end

local WELCOME = setting("welcome", "Welcome to freeroam. Type /help for the commands.")
local ANNOUNCE = setting("announce", true)
local PROTECTION_MS = setting("spawn_protection_seconds", 10) * 1000
local TELEPORT_COOLDOWN_MS = setting("teleport_cooldown_seconds", 3) * 1000
local COMBAT_LOCK_MS = setting("combat_lock_seconds", 10) * 1000
local PLAYERS_SET_WORLD = setting("players_set_time_and_weather", true)
local WORLD_COOLDOWN_MS = setting("time_and_weather_cooldown_seconds", 30) * 1000
local SOLO_BASE = setting("solo_world_base", 1000)
local WEAPON_COOLDOWN_MS = setting("weapon_cooldown_seconds", 2) * 1000

------------------------------------------------------------------------------------------------
-- 2. Helpers
------------------------------------------------------------------------------------------------

local function tell(id, text) vicemp.sendMessage(id, text) end
local function everyone(text) vicemp.sendMessage(nil, text) end

-- Defined in section 4; a player who is leaving is no longer in vicemp.players(), so their
-- name is kept there too.
local state

local function name_of(id)
    local p = vicemp.player(id)
    if p then return p.name end
    local s = state and state[id]
    return s and s.name or ("player " .. tostring(id))
end

-- "3" or "ali" -> a player table. A number is an id; text matches the start of a name, any
-- case, and must match only one player.
local function find_player(arg)
    if arg == nil then return nil, "say which player (id or name)" end
    local id = tonumber(arg)
    if id then
        local p = vicemp.player(id)
        if p then return p end
        return nil, "no player " .. arg
    end
    local wanted, found = arg:lower(), nil
    for _, p in ipairs(vicemp.players()) do
        if p.name:lower() == wanted then return p end
        if p.name:lower():sub(1, #wanted) == wanted then
            if found then return nil, "more than one name starts with " .. arg end
            found = p
        end
    end
    if found then return found end
    return nil, "nobody called " .. arg
end

-- Everything after the first `skip` words of a command, as one line.
local function rest(skip, ...)
    return table.concat({ ... }, " ", skip + 1)
end

local function since(t) return vicemp.time() - (t or -math.huge) end

local function format_position(x, y, z) return ("%.1f, %.1f, %.1f"):format(x, y, z) end

------------------------------------------------------------------------------------------------
-- 3. Places
------------------------------------------------------------------------------------------------

-- Places come from two sources: [config.locations] in resource.toml, and places the operator
-- added at the console, kept in vicemp.store. vicemp.store holds text, numbers and booleans, so
-- the table of places is stored as one JSON text.
local STORE_KEY = "locations"
local places = {}

local function valid_name(name)
    return type(name) == "string" and #name >= 1 and #name <= 32 and name:match("^[%w_%-]+$") ~= nil
end

local function valid_point(p)
    return type(p) == "table" and #p == 3 and type(p[1]) == "number" and type(p[2]) == "number"
        and type(p[3]) == "number"
end

for name, point in pairs(setting("locations", {})) do
    if valid_name(name) and valid_point(point) then
        places[name:lower()] = { point[1], point[2], point[3] }
    else
        vicemp.log("ignoring config location " .. tostring(name) .. ": want a name and [x, y, z]")
    end
end

-- Places the console added. Only these are stored; config places stay in resource.toml, and a
-- stored place of the same name wins.
local added = {}
do
    local saved = vicemp.store.get(STORE_KEY)
    if saved then
        local decoded, err = vicemp.json.decode(saved)
        if type(decoded) == "table" then
            for name, point in pairs(decoded) do
                if valid_name(name) and valid_point(point) then
                    places[name], added[name] = point, true
                end
            end
        else
            vicemp.log("stored locations do not read (" .. tostring(err) .. "); ignoring them")
        end
    end
end

local function save_places()
    local out = {}
    for name in pairs(added) do out[name] = places[name] end
    vicemp.store.set(STORE_KEY, vicemp.json.encode(out))
end

local function place_names()
    local names = {}
    for name in pairs(places) do table.insert(names, name) end
    table.sort(names)
    return names
end

------------------------------------------------------------------------------------------------
-- 4. Player state
------------------------------------------------------------------------------------------------

-- Per-player state lives only while the player is connected. Names are not accounts (anyone can
-- join with any free name), so nothing here is kept by name across visits.
state = {}
local last_world_change = nil

vicemp.on("playerJoin", function(id, name)
    state[id] = {
        name = name,
        joined = vicemp.time(),
        passive = false,
        solo = false,
        saved = nil,          -- {x, y, z} from /savepos
        last_teleport = nil,  -- vicemp.time() of their last teleport
        last_fight = nil,     -- vicemp.time() of their last hit, given or taken
    }
    if WELCOME ~= "" then tell(id, WELCOME) end
    if ANNOUNCE then everyone(name .. " joined") end
end)

vicemp.on("playerLeave", function(id, reason)
    if ANNOUNCE then everyone(name_of(id) .. " left (" .. reason .. ")") end
    state[id] = nil
end)

-- Players already in when the resource (re)starts get a fresh state too.
for _, p in ipairs(vicemp.players()) do
    state[p.id] = { name = p.name, joined = -math.huge, passive = false, solo = p.world ~= 0 }
end

local function in_fight(id)
    local s = state[id]
    return s ~= nil and since(s.last_fight) < COMBAT_LOCK_MS
end

------------------------------------------------------------------------------------------------
-- 5. Combat
------------------------------------------------------------------------------------------------

-- Return false from playerHit to cancel the hit: the victim's game never applies it.
vicemp.on("playerHit", function(attacker, victim, amount)
    local a, v = state[attacker], state[victim]
    if not a or not v then return end
    if a.passive or v.passive then return false end
    if since(v.joined) < PROTECTION_MS then return false end
    -- The hit stands (unless another resource cancels it): both are now in a fight.
    local now = vicemp.time()
    a.last_fight, v.last_fight = now, now
end)

vicemp.on("playerDeath", function(id, killer)
    if not ANNOUNCE then return end
    if killer then
        everyone(name_of(id) .. " was killed by " .. name_of(killer))
    else
        everyone(name_of(id) .. " died")
    end
end)

------------------------------------------------------------------------------------------------
-- 6. Commands
------------------------------------------------------------------------------------------------

-- Moves a player, after the checks every teleport shares. Returns true if it moved them.
local function teleport(id, x, y, z, why)
    local s = state[id]
    if not s then return false end
    if in_fight(id) then
        tell(id, "You are in a fight: wait a few seconds")
        return false
    end
    local wait = TELEPORT_COOLDOWN_MS - since(s.last_teleport)
    if wait > 0 then
        tell(id, ("Wait %.0f s before teleporting again"):format(math.ceil(wait / 1000)))
        return false
    end
    vicemp.setPosition(id, x, y, z)
    s.last_teleport = vicemp.time()
    vicemp.emit("freeroam:teleported", id, why)
    return true
end

local HELP = {
    "/go <place>, /places: teleport to a named place",
    "/goto <player>: teleport to a player   /savepos, /loadpos: keep a spot",
    "/weapons, /weapon <number or name> [amount 1-10]: take a weapon",
    "/passive: no fighting   /solo: your own empty world",
    "/heal, /kill, /pos, /players, /pm <player> <text>",
    "/time <hour> [minute], /weather <name>",
}

vicemp.playerCommand("help", function(id)
    for _, line in ipairs(HELP) do tell(id, line) end
end)

vicemp.playerCommand("places", function(id)
    local names = place_names()
    if #names == 0 then
        tell(id, "No places yet (the server operator adds them)")
    else
        tell(id, "Places: " .. table.concat(names, ", "))
    end
end)

vicemp.playerCommand("go", function(id, name)
    if not name then return tell(id, "Usage: /go <place> (see /places)") end
    local p = places[name:lower()]
    if not p then return tell(id, "No place called " .. name .. " (see /places)") end
    if teleport(id, p[1], p[2], p[3], name:lower()) then tell(id, "Welcome to " .. name:lower()) end
end)

vicemp.playerCommand("goto", function(id, arg)
    local target, err = find_player(arg)
    if not target then return tell(id, err) end
    if target.id == id then return tell(id, "That is you") end
    local me = vicemp.player(id)
    if me and me.world ~= target.world then return tell(id, target.name .. " is in another world") end
    -- Two metres to the side, so the two characters do not stand inside each other.
    if teleport(id, target.x + 2, target.y, target.z, "player") then
        tell(id, "Teleported to " .. target.name)
        tell(target.id, name_of(id) .. " teleported to you")
    end
end)

vicemp.playerCommand("savepos", function(id)
    local p = vicemp.player(id)
    if not p then return end
    state[id].saved = { p.x, p.y, p.z }
    tell(id, "Saved " .. format_position(p.x, p.y, p.z) .. ": /loadpos to come back")
end)

vicemp.playerCommand("loadpos", function(id)
    local saved = state[id].saved
    if not saved then return tell(id, "Nothing saved yet: /savepos first") end
    if teleport(id, saved[1], saved[2], saved[3], "saved") then tell(id, "Back at your saved spot") end
end)

vicemp.playerCommand("pos", function(id)
    local p = vicemp.player(id)
    if p then tell(id, format_position(p.x, p.y, p.z) .. " in world " .. p.world) end
end)

vicemp.playerCommand("heal", function(id)
    local p = vicemp.player(id)
    if not p or not p.maxHealth then return tell(id, "Your game has not reported your health yet") end
    if p.health == 0 then return tell(id, "You are dead") end
    if in_fight(id) then return tell(id, "You are in a fight: wait a few seconds") end
    vicemp.setHealth(id, p.maxHealth)
    tell(id, "Healed")
end)

vicemp.playerCommand("kill", function(id)
    vicemp.setHealth(id, 0)
end)

vicemp.playerCommand("passive", function(id)
    local s = state[id]
    if not s.passive and in_fight(id) then return tell(id, "You are in a fight: wait a few seconds") end
    s.passive = not s.passive
    tell(id, s.passive and "Passive: nobody can hurt you, and you cannot hurt anyone"
        or "Passive off: you can fight again")
end)

vicemp.playerCommand("solo", function(id)
    local s = state[id]
    s.solo = not s.solo
    if s.solo then
        vicemp.setWorld(id, SOLO_BASE + id)
        tell(id, "You are alone in your own world. /solo again to come back")
    else
        vicemp.setWorld(id, 0)
        tell(id, "Back in the shared world")
    end
end)

vicemp.playerCommand("players", function(id)
    local list = {}
    for _, p in ipairs(vicemp.players()) do
        table.insert(list, ("%d %s%s"):format(p.id, p.name, p.ping and (" " .. p.ping .. "ms") or ""))
    end
    tell(id, #list .. " online: " .. table.concat(list, ", "))
end)

vicemp.playerCommand("pm", function(id, arg, ...)
    local target, err = find_player(arg)
    if not target then return tell(id, err) end
    local text = rest(0, ...)
    if text == "" then return tell(id, "Usage: /pm <player> <text>") end
    tell(target.id, "(pm from " .. name_of(id) .. ") " .. text)
    tell(id, "(pm to " .. target.name .. ") " .. text)
end)

-- Weapons: the game's item hashes from [config] weapons, picked by number, plus any names the
-- operator gave in [config.weapon_names]. vicemp.giveWeapon checks the hash's form; whether the
-- game accepts it shows only in the player's game (its log says).
local weapons = {}       -- number -> hash text
local weapon_names = {}  -- lower-case name -> hash text
for i, h in ipairs(setting("weapons", {})) do
    if type(h) == "string" and h:match("^0x%x+$") then
        weapons[i] = h
    else
        vicemp.log("ignoring weapon " .. i .. ": want \"0x...\"")
    end
end
for name, h in pairs(setting("weapon_names", {})) do
    if type(h) == "string" and h:match("^0x%x+$") and valid_name(name) then
        weapon_names[name:lower()] = h
    else
        vicemp.log("ignoring weapon name " .. tostring(name) .. ": want name = \"0x...\"")
    end
end

local function name_for(hash)
    for name, h in pairs(weapon_names) do
        if h:lower() == hash:lower() then return name end
    end
    return nil
end

vicemp.playerCommand("weapons", function(id)
    local line = "Weapons:"
    for i, h in ipairs(weapons) do
        local entry = (" %d"):format(i) .. (name_for(h) and ("=" .. name_for(h)) or "")
        if #line + #entry > 190 then
            tell(id, line)
            line = "        "
        end
        line = line .. entry
    end
    tell(id, #weapons == 0 and "No weapons on this server" or line)
    local names = {}
    for name in pairs(weapon_names) do table.insert(names, name) end
    table.sort(names)
    if #names > 0 then tell(id, "By name: " .. table.concat(names, ", ")) end
end)

vicemp.playerCommand("weapon", function(id, which, amount)
    if not which then return tell(id, "Usage: /weapon <number or name> [amount 1-10] (see /weapons)") end
    local hash = weapon_names[which:lower()] or weapons[tonumber(which) or -1]
    if not hash then return tell(id, "No weapon " .. which .. " (see /weapons)") end
    local n = tonumber(amount or "1")
    if not n or n < 1 or n > 10 or n % 1 ~= 0 then return tell(id, "The amount is 1 to 10") end
    local s = state[id]
    local wait = WEAPON_COOLDOWN_MS - since(s.last_weapon)
    if wait > 0 then return tell(id, ("Wait %.0f s"):format(math.ceil(wait / 1000))) end
    s.last_weapon = vicemp.time()
    vicemp.giveWeapon(id, hash, n)
    tell(id, "Weapon " .. which .. " (" .. hash .. ") on its way")
end)

-- Time and weather are the same for everyone, so changes from players share one cooldown.
local function may_change_world(id)
    if not PLAYERS_SET_WORLD then
        tell(id, "Only the server operator changes the time and weather here")
        return false
    end
    local wait = WORLD_COOLDOWN_MS - since(last_world_change)
    if wait > 0 then
        tell(id, ("Wait %.0f s: the time or weather was just changed"):format(math.ceil(wait / 1000)))
        return false
    end
    return true
end

vicemp.playerCommand("time", function(id, hours, minutes)
    local h, m = tonumber(hours), tonumber(minutes or "0")
    if not h or not m or h < 0 or h > 23 or m < 0 or m > 59 or h % 1 ~= 0 or m % 1 ~= 0 then
        return tell(id, "Usage: /time <hour 0-23> [minute 0-59]")
    end
    if not may_change_world(id) then return end
    vicemp.setTime(h, m)
    last_world_change = vicemp.time()
    everyone(("%s set the time to %02d:%02d"):format(name_of(id), h, m))
end)

vicemp.playerCommand("weather", function(id, name)
    -- Only names: a "0x..." hash is for operators who know what it is.
    if not name or not name:match("^%a+$") then return tell(id, "Usage: /weather <name>, e.g. SUNNY, RAIN, FOG") end
    if not may_change_world(id) then return end
    vicemp.setWeather(name:upper())
    last_world_change = vicemp.time()
    everyone(name_of(id) .. " set the weather to " .. name:upper())
end)

------------------------------------------------------------------------------------------------
-- 7. Console
------------------------------------------------------------------------------------------------

-- `loc add <name> <player id>`: a place where that player stands now.
-- `loc remove <name>`, `loc list`.
vicemp.command("loc", function(sub, name, who)
    if sub == "list" then
        for _, n in ipairs(place_names()) do
            local p = places[n]
            vicemp.log(n .. ": " .. format_position(p[1], p[2], p[3]) .. (added[n] and "" or " (config)"))
        end
        vicemp.log(#place_names() .. " places")
    elseif sub == "add" then
        if not valid_name(name) then return vicemp.log("loc add <name> <player id>: name is 1-32 letters, digits, _ or -") end
        local p = vicemp.player(tonumber(who) or -1)
        if not p then return vicemp.log("loc add " .. name .. " <player id>: no such player") end
        local key = name:lower()
        places[key] = { p.x, p.y, p.z }
        added[key] = true
        save_places()
        vicemp.log("place " .. key .. " at " .. format_position(p.x, p.y, p.z))
    elseif sub == "remove" then
        local key = (name or ""):lower()
        if not added[key] then
            return vicemp.log(places[key] and (key .. " comes from resource.toml: remove it there")
                or ("no place " .. tostring(name)))
        end
        places[key], added[key] = nil, nil
        save_places()
        vicemp.log("removed " .. key)
    else
        vicemp.log("loc list | loc add <name> <player id> | loc remove <name>")
    end
end)

-- `weapons test <player id>`: gives that player every listed weapon, one every 6 s, to find out
-- which hashes the game accepts. The answers are in the player's own game log, one line per
-- weapon about 5 s after it was given ("weapon 0x...: the player has it" or "does not have it"):
-- the server never learns them. `weapons stop` ends a test.
local WEAPON_TEST_STEP_MS = 6000
local weapon_test = nil  -- { id, next, timer }

local function stop_weapon_test(why)
    if not weapon_test then return end
    vicemp.clearTimer(weapon_test.timer)
    vicemp.log(("weapon test for player %d stopped at %d of %d: %s"):format(weapon_test.id, weapon_test.next - 1, #weapons, why))
    weapon_test = nil
end

vicemp.command("weapons", function(sub, who)
    if sub == "test" then
        local p = vicemp.player(tonumber(who) or -1)
        if not p then return vicemp.log("weapons test <player id>: no such player") end
        if #weapons == 0 then return vicemp.log("no weapons listed in [config] weapons") end
        stop_weapon_test("a new test started")
        weapon_test = { id = p.id, next = 1 }
        weapon_test.timer = vicemp.setInterval(WEAPON_TEST_STEP_MS, function()
            local t = weapon_test
            if not t then return end
            if not vicemp.player(t.id) then return stop_weapon_test("the player left") end
            local h = weapons[t.next]
            vicemp.giveWeapon(t.id, h, 1)
            vicemp.log(("weapon test %d/%d: gave %s to %s"):format(t.next, #weapons, h, name_of(t.id)))
            t.next = t.next + 1
            if t.next > #weapons then
                vicemp.clearTimer(t.timer)
                weapon_test = nil
                vicemp.log("weapon test done: the answers are in the player's game log")
            end
        end)
        vicemp.log(("weapon test: %d weapons for %s, one every %d s (about %d min)"):format(
            #weapons, p.name, WEAPON_TEST_STEP_MS / 1000, math.ceil(#weapons * WEAPON_TEST_STEP_MS / 60000)))
    elseif sub == "stop" then
        if weapon_test then stop_weapon_test("stopped at the console") else vicemp.log("no weapon test running") end
    else
        vicemp.log("weapons test <player id> | weapons stop")
    end
end)

------------------------------------------------------------------------------------------------
-- 8. For other resources
------------------------------------------------------------------------------------------------

-- Other resources can build on this one without copying it, e.g. a race resource that keeps
-- passive players out of races:
--   local passive = vicemp.call("freeroam", "isPassive", id)
-- and listen for teleports:
--   vicemp.on("freeroam:teleported", function(id, why) ... end)   -- why: a place name,
--                                                                    -- "player" or "saved"
-- Exports run with freeroam's permissions, so only harmless reads are exported.
vicemp.export("isPassive", function(id)
    local s = state[id]
    return s ~= nil and s.passive
end)

vicemp.export("places", function()
    local out = {}
    for name, p in pairs(places) do out[name] = { p[1], p[2], p[3] } end
    return out
end)

vicemp.log(("started with %d places"):format(#place_names()))
