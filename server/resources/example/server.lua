-- An example ViceMP resource. Start it by adding "example" to [resources] start in server.toml,
-- or type `start example` at the server console. The API is in docs/scripting.md.

-- Seconds after joining during which a player cannot be hurt.
local PROTECTION_SECONDS = 10

local joined_at = {}

vicemp.on("playerJoin", function(id, name)
    joined_at[id] = vicemp.time()
    vicemp.log(name .. " joined (" .. #vicemp.players() .. " online)")
end)

vicemp.on("playerLeave", function(id, reason)
    joined_at[id] = nil
    vicemp.log("player " .. id .. " left: " .. reason)
end)

vicemp.on("playerDeath", function(id, killer)
    local victim = vicemp.player(id)
    local name = victim and victim.name or ("player " .. id)
    if killer then
        local k = vicemp.player(killer)
        vicemp.log(name .. " was killed by " .. (k and k.name or ("player " .. killer)))
    else
        vicemp.log(name .. " died")
    end
end)

vicemp.on("playerHit", function(attacker, victim, amount)
    local since = joined_at[victim]
    if since and vicemp.time() - since < PROTECTION_SECONDS * 1000 then
        return false -- still protected: the hit does nothing
    end
end)

-- Console: `time 21 30`
vicemp.command("time", function(hours, minutes)
    vicemp.setTime(tonumber(hours) or 12, tonumber(minutes) or 0)
end)

-- Console: `weather THUNDERSTORM`
vicemp.command("weather", function(name)
    vicemp.setWeather(name or "")
end)
