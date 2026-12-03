# bp_ort
(bots plugin or other)

the main feature of this plugin is ofc the [bots](./bp_ort/bots.md).
Other features that this plugin offers :
- [serialized_io](./serialized_io.md)
- [server-side name overrides](./bp_ort/name_overrides.md)
- [admin abuse](./bp_ort/admin_abuse.md)
- bringing back a less extensive version of r_drawworld
- "other testing functionality"

## current sq api

### bots

- `void function BotSetTitan(entity bot, string titan)` sets the titan type for the bot
- `void function BotSetTargetPos(entity bot, vector target)` sets a goal for goal follower ai to follow
- `void function BotSetSimulationType(entity bot, int sim_type)` sets the bot index for a bot (doesn't work when called right after a bot is spawned)
- `entity ornull function BotSpawn(string bot_name)` tries to spawn one bot immediately and returns null if the server is busy, the spawn cooldown is active, or no slot is free. Pass an empty name to choose from the name pool.
- `void function BotQueueSpawn(string bot_name)` queues one spawn using the same pacing as the console command.
- `void function AddBotName(string bot_name)` adds a bot name to the random name list
- `void function ClearBotNames()` removes all bot names from the random name list (scary!)

### navigation

- `var ornull function NavigationCreate(int hull)`
- `void function NavigationFindPath(var nav, vector start, vector end)`
- `array<vector> function NavigationGetAllPoints(var nav)`
- `vector ornull function NavigationNextPoint(var nav)`

**Code Callback** - the plugin attempts to call the following functions when the player connects which are not defined anywhere (aka you can define them)

- `string function CodeCallBack_CanChangeName(string uid, string name)`
- `string function CodeCallBack_CanChangeClangTag(string uid, string clan_tag)`

### name overrides

- `void function RememberNameOverride(entity player, string name, string clan_tag )`

the plugin stores a name and clan tag for a player internally and will set them for the player on their next connection attempt

- `void function RememberNameOverrideUid(string uid, string name, string clan_tag )`

## bots 

### bot names
Bots draw from a pool of fictional usernames and skip names already in use. Set `bot_names` to a comma-separated pool or supply a name to `bot_spawn`.

### bot ai

the two most useful ones would be simply standing still (0) (for testing stuff) or the combat ai (6)

the combat ai is currently very not very smart since it just chases the closest enemy and tries to kill them

### important convars for bots

- `bot_cmds_type <index:int>`
controls which behavior is the default for the bots

- `bot_clang_tag <tag:string>`
  sets the clan tag for newly spawned bots. The default is blank.

### most important command

- `bot_spawn [name] [team] [ai]` queues one bot.
- `bot_spawn_many <count>` queues up to 32 bots. The server processes them individually as slots become available.

other ones are found under `bot_` namespace (they are not so important)

### all the ai indices
- 0 => stand still
- 1 => crouch rapidly
- 2 => walk around mp_box
- 3 => chase player0
- 4 => shoot at closest enemy
- 5 => shoot at closest enemy + walk to them
- 6 => "combat ai"
- 7 => goal follower assigned from scripts
- 8 => headhunter ai
- 9 => ctf ai
- 10 => amped hardpoint ai (requires navmesh)
- 11 => reserved
- 12 => slow crouching 
- 13 => follows farthest player 
- 14 => follows closest player  
- 15 => smth silly idk #1 
- 16 => smth silly idk #2 
- 17 => view debugger
- 18 => battery yoinker
- 19 => simply embarks into their titan
- 20 => failed slide hopping
- 21 => peaceful goal follower
- 22 => clear goal
- 23 => look at goal
- 30 => use offhand ability 0
- 31 => use offhand ability 1
- 32 => use offhand ability 2
- 33 => use offhand ability 3
- 34 => use offhand ability 4
- 100 => OctBots pilots use 3D routes, wallruns, and vaults. Boarding and Titan combat use the legacy AI. Requires a matching `octbots.dll` next to `bp_ort.dll`.

Navigation in modes 6, 7, 8, 9, 10, 11, 13, 14, 18, 19, and 21 uses the map's navmesh. Bots skip pathing when the required navigation hull is unavailable.

### comments on "combat ai" and it's derivatives
Legacy combat supports Titan boarding and combat. With BotExtras, `auto_select_gamemode 1` selects an AI when a map loads. Set `bot_prefer_octbots 0` to select the legacy AI for the game mode even if OctBots is installed. Set `auto_select_gamemode 0` to keep a manually selected `bot_cmds_type` across map loads.

like the one before it but it now accepts a uid so that it can be set before anyone joins

btw the cvar `bot_uwufy` controls if connecting players will get their name uwufied (it's disabled by default now)

# BotExtras

Install the `cat_or_not.BotExtras` directory alongside the DLL under `R2Northstar/mods` for private-match autofill and randomized profiles.

- `bot_private_autofill 1` fills free slots after the intro in private matches. It counts connected humans and existing bots and respects playlist and engine capacity. After a failed connection, it waits at least 5 seconds and tries again once clients are ready. Consecutive failures increase the delay up to 30 seconds.
- `bot_random_profiles 1` assigns each bot a displayed level and generation, a banner, a callsign icon, two pilot loadouts, and a preferred Titan loadout from compatible game catalog entries. The primary loadout is used most often. If progression is enabled, the mod attempts to unlock selected items for that fake client through the game's ownership API.

## Match rotation and OctBots navmeshes

Northstar's `ns_should_return_to_lobby 0` uses the current playlist's built-in rotation. It follows playlist order and can fall back to the playlist's first mode and map when the current mode's list ends. The default `1` returns to the private lobby.

OctBots caches generated maps under `R2Northstar/octnavs`. To prebuild the supported maps, close Northstar, put `tf2-vpkunpack` on PATH, and run the script below from the repository root after building `bspeater`. The script also checks `%LOCALAPPDATA%/bp-ort-tools` for the unpacker. It processes maps one at a time, skips existing nonempty cache files, and removes its extraction workspace after a successful batch.

```powershell
.\tools\prebuild-octbots-navmeshes.ps1 -GameDirectory "<Titanfall 2 folder>"
```

# TODO move this into sub categories
