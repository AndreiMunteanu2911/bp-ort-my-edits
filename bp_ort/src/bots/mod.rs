use mid::utils::from_char_ptr;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rand::Rng;
use rrplug::{
    bindings::{
        class_types::{
            cbaseentity::CBaseEntity,
            client::{CClient, PersistenceReady, SignonState},
            cplayer::CPlayer,
        },
        cvar::convar::FCVAR_GAMEDLL,
    },
    exports::OnceCell,
    mid::{squirrel::SQVM_SERVER, utils::try_cstring},
    prelude::*,
};
use shared::{
    bindings::HostState,
    classes::TitanClass,
    utils::{get_player_index, nudge_type},
};
use simple_bot_manager::ManagerData;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    ops::Not,
    sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
    time::{Duration, Instant},
};

use crate::{
    PLUGIN,
    bindings::{ENGINE_FUNCTIONS, EngineFunctions, SERVER_FUNCTIONS, ServerFunctions, server_state_t},
    bots::{
        convars::register_required_convars,
        debug_commands::register_debug_concommands,
        detour::{hook_engine, hook_server},
    },
    interfaces::ENGINE_INTERFACES,
    navmesh::navigation::Navigation,
    utils::{get_c_char_array, iterate_c_array_sized},
};

mod cmds;
mod cmds_exec;
mod cmds_helper;
mod cmds_interface;
pub mod cmds_utils;
mod convars;
mod debug_commands;
mod detour;
mod netvars;
mod persistence;
mod set_on_join;
mod simple_bot_manager;

pub const DEFAULT_SIMULATE_TYPE: i32 = 6;
pub const OCTBOTS_SIMULATE_TYPE: i32 = 100;

static BASE_AIM_PENALTY: OnceCell<ConVarStruct> = OnceCell::new();
static CLAN_TAG_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
static BOT_NAMES_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
pub static SIMULATE_TYPE_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
pub static UWUFY_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();

pub static AIM_PENALTY_VALUE: AtomicI32 = AtomicI32::new(100);

pub(super) static BOT_DATA_MAP: EngineGlobal<RefCell<Lazy<[BotData; 64]>>> =
    EngineGlobal::new(RefCell::new(Lazy::new(|| {
        std::array::from_fn(|_| BotData::default())
    })));
pub(super) static SHARED_BOT_DATA: EngineGlobal<Lazy<RefCell<BotShared>>> =
    EngineGlobal::new(Lazy::new(|| RefCell::new(BotShared::default())));

#[derive(Debug, Default)]
pub(super) struct BotData {
    sim_type: Option<i32>,
    edict: u16,
    command_number: u32,
    next_repath: f32,
    carrying_battery: bool,
    titan: TitanClass,
    counter: u32,
    nav_query: Option<Navigation>,
    next_target_pos: Vector3,
    last_time_node_reached: f32,
    jump_delay: f32,
    jump_delay_obstacle: f32,
    jump_hold: u32,
    last_bad_path: f32,
    last_target_index: usize,
    target_pos: Vector3,
    last_shot: f32,
    should_recalculate_path: bool,
    next_check: f32,
    has_started_to_slide_hop: bool,
    approach_range: Option<f32>,
    spread: [Vector3; 20],
    spread_offset: usize,
    patrol_target: Option<Vector3>,
    last_moved_from_cap: f32,
}

#[derive(Debug)]
pub(super) struct BotShared {
    reserved_targets: [(f32, u32); 64],
    claimed_hardpoints: HashMap<Vector3, usize>,
}

impl Default for BotShared {
    fn default() -> Self {
        Self {
            reserved_targets: std::array::from_fn(|_| Default::default()),
            claimed_hardpoints: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct Bots {
    pub clang_tag: Mutex<String>,
    pub generic_bot_names: Mutex<Vec<String>>,
    pub next_bot_names: Mutex<Vec<String>>,
    pub max_players: AtomicU32,
    pub max_teams: AtomicU32,
    pub player_names: Mutex<HashMap<[i8; 32], (String, String)>>,
    pub manager_data: Mutex<simple_bot_manager::ManagerData>,
    pub external_simulations: &'static cmds_interface::ExternalSimulations,
    pub bot_loadouts: persistence::BotLoadouts,
    private_lobby_pending: AtomicBool,
    pending_spawns: Mutex<VecDeque<SpawnRequest>>,
    spawn_pacing: Mutex<SpawnPacing>,
}

#[derive(Debug)]
struct SpawnPacing {
    next_at: Instant,
    retry_delay: Duration,
}

impl SpawnPacing {
    const INTERVAL: Duration = Duration::from_millis(450);
    const FIRST_RETRY: Duration = Duration::from_secs(5);
    const MAX_RETRY: Duration = Duration::from_secs(30);

    fn new(now: Instant) -> Self {
        Self {
            next_at: now,
            retry_delay: Self::FIRST_RETRY,
        }
    }

    fn record_failure(&mut self, now: Instant) -> Duration {
        let delay = self.retry_delay;
        self.next_at = now + delay;
        self.retry_delay = (delay * 2).min(Self::MAX_RETRY);
        delay
    }

    fn record_success(&mut self) {
        self.retry_delay = Self::FIRST_RETRY;
    }
}

#[test]
fn failed_bot_spawns_get_a_bounded_retry_delay_until_a_success() {
    let mut now = Instant::now();
    let mut pacing = SpawnPacing::new(now);
    for seconds in [5, 10, 20, 30, 30] {
        let expected = Duration::from_secs(seconds);
        assert_eq!(pacing.record_failure(now), expected);
        assert_eq!(pacing.next_at, now + expected);
        now = pacing.next_at;
    }

    pacing.record_success();
    assert_eq!(pacing.record_failure(now), SpawnPacing::FIRST_RETRY);
}

#[derive(Debug)]
struct SpawnRequest {
    name: Option<String>,
    team: Option<i32>,
    sim_type: Option<i32>,
}

const CLIENT_SLOTS: u32 = 32;
const DEFAULT_NAMES: &str = "mossbyte,kev_47,StaticMoth,Juniper,orbitkid,LowBattery,PatchCable,vesper9,ana_works,softreset,NorthBirch,hexlark,sam_afterdark,BlueKite,sloworbit,cloudtape,Reed77,glitchmint,RiverTape,SableFox,milo_6,NightBus,echo_Park,lantern32,VioletRelay,danaq,SnowSignal,ren_codes,CinderLake,Rookline,olive_io,HushCircuit";

impl Bots {
    fn spawn_capacity(&self) -> u32 {
        let playlist_limit = self.max_players.load(Ordering::Acquire).min(CLIENT_SLOTS);
        let engine_limit = unsafe { ENGINE_INTERFACES.wait().engine_server.GetServerClientCapacity() }
            .clamp(0, CLIENT_SLOTS as i32) as u32;
        let limit = playlist_limit.min(engine_limit);
        self.manager_data
            .lock()
            .private_capacity()
            .map_or(limit, |private_limit| private_limit.min(limit))
    }
}

impl Plugin for Bots {
    const PLUGIN_INFO: PluginInfo =
        PluginInfo::new(c"Bots", c"BOTS_____", c"BOTS", PluginContext::all());

    fn new(_: bool) -> Self {
        register_sq_functions(bot_set_titan);
        register_sq_functions(bot_set_target_pos);
        register_sq_functions(bot_set_sim_type);
        register_sq_functions(bot_spawn);
        register_sq_functions(bot_queue_spawn);
        register_sq_functions(bot_record_private_lobby);
        register_sq_functions(bot_take_private_lobby);
        register_sq_functions(bot_set_battery_state);
        register_sq_functions(remember_name_override);
        register_sq_functions(remember_name_override_uid);
        simple_bot_manager::register_manager_sq_functions();
        let external_simulations = unsafe {
            register_interface(
                "ExternalSimulation001",
                cmds_interface::ExternalSimulations::new(),
            )
        };

        let bot_names = DEFAULT_NAMES.split(',').map(str::to_owned).collect::<Vec<_>>();

        Self {
            clang_tag: Mutex::new(String::new()),
            next_bot_names: Mutex::new(bot_names.clone()),
            generic_bot_names: Mutex::new(bot_names),
            max_players: AtomicU32::new(32),
            max_teams: AtomicU32::new(2),
            player_names: Mutex::new(HashMap::new()),
            manager_data: Mutex::new(ManagerData::default()),
            external_simulations,
            bot_loadouts: persistence::BotLoadouts::new(),
            private_lobby_pending: AtomicBool::new(false),
            pending_spawns: Mutex::new(VecDeque::new()),
            spawn_pacing: Mutex::new(SpawnPacing::new(Instant::now())),
        }
    }

    fn on_sqvm_created(&self, handle: &CSquirrelVMHandle, _token: EngineToken) {
        match handle.get_context() {
            ScriptContext::SERVER => {}
            _ => return,
        }

        cmds::reset_on_new_game();

        self.next_bot_names.lock().clear();
        self.pending_spawns.lock().clear();
        *self.spawn_pacing.lock() = SpawnPacing::new(Instant::now());
        self.manager_data.lock().reset_match();

        let max_players: u32 = unsafe {
            from_char_ptr((ENGINE_FUNCTIONS.wait().get_current_playlist_var)(
                c"max_players"
                    .as_ptr()
                    .cast::<i8>()
                    .as_ref()
                    .unwrap_or_else(|| &*c"err".as_ptr()),
                false as i32,
            ))
        }
        .parse()
        .unwrap_or_else(|_| {
            log::warn!("max_players is undefined; using default of 32");
            32
        });

        let max_teams: u32 = unsafe {
            from_char_ptr((ENGINE_FUNCTIONS.wait().get_current_playlist_var)(
                c"max_teams"
                    .as_ptr()
                    .cast::<i8>()
                    .as_ref()
                    .unwrap_or_else(|| &*c"err".as_ptr()),
                false as i32,
            ))
        }
        .parse()
        .unwrap_or_else(|_| {
            log::warn!("max_teams is undefined; using default of 2");
            2
        });

        log::info!("MAX_PLAYERS is set to {max_players}");
        log::info!("MAX_TEAMS is set to {max_teams}");

        self.max_players.store(max_players.min(CLIENT_SLOTS), Ordering::Release);
        self.max_teams.store(max_teams, Ordering::Release);
    }

    fn on_sqvm_destroyed(&self, handle: &CSquirrelVMHandle, _token: EngineToken) {
        if let ScriptContext::SERVER = handle.get_context() {
            let engine_functions = ENGINE_FUNCTIONS.wait();
            unsafe {
                iterate_c_array_sized::<_, 32>(engine_functions.client_array.into())
                    .filter(|client| {
                        client.m_nSignonState == SignonState::FULL && client.m_bFakePlayer
                    })
                    .for_each(|client| {
                        (engine_functions.cclient_disconnect)(
                            (client as *const CClient).cast_mut(),
                            1,
                            c"no reason".as_ptr().cast(),
                        )
                    });
            }
        }
    }

    fn on_dll_load(&self, engine: Option<&EngineData>, dll_ptr: &DLLPointer, token: EngineToken) {
        match dll_ptr.which_dll() {
            rrplug::mid::engine::WhichDll::Engine => hook_engine(dll_ptr.get_dll_ptr()),
            rrplug::mid::engine::WhichDll::Server => hook_server(dll_ptr.get_dll_ptr()),
            _ => {}
        }

        let Some(engine) = engine else { return };

        let convar = ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(clang_tag_changed),
                ..ConVarRegister::mandatory(
                    "bot_clang_tag",
                    "",
                    FCVAR_GAMEDLL as i32,
                    "the clan tag for the bot",
                )
            },
            token,
        )
        .expect("failed to register the convar");
        _ = CLAN_TAG_CONVAR.set(convar);
        _ = BOT_NAMES_CONVAR.set(ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(bot_names_changed),
                ..ConVarRegister::mandatory("bot_names", DEFAULT_NAMES, FCVAR_GAMEDLL as i32,
                    "comma-separated pool of bot usernames")
            },
            token,
        ).expect("failed to register bot_names"));

        let convar = ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(aim_penalty_changed),
                ..ConVarRegister::mandatory(
                    "bot_aim_penalty_speed",
                    "100",
                    FCVAR_GAMEDLL as i32,
                    "the speed at which bots start having random aim applied",
                )
            },
            token,
        )
        .expect("failed to register the convar");
        _ = BASE_AIM_PENALTY.set(convar);

        let simulate_convar = ConVarStruct::try_new(&ConVarRegister::new(
                "bot_cmds_type",
                DEFAULT_SIMULATE_TYPE.to_string(),
                FCVAR_GAMEDLL as i32,
                "the type of cmds running for bots; 0 = null, 1 = frog, 2 = following player 0, 3 = firing, 5 = firing and moving to a player, 5 = going forward",
            ), token
        ).expect("failed to register the convar");

        _ = SIMULATE_TYPE_CONVAR.set(simulate_convar);

        _ = UWUFY_CONVAR.set(
            ConVarStruct::try_new(
                &ConVarRegister::new(
                    "bot_uwufy",
                    "0",
                    FCVAR_GAMEDLL as i32,
                    "decides weather connecting player should have their name uwufyied",
                ),
                token,
            )
            .expect("failed to register the bot_uwufy convar"),
        );

        _ = engine.register_concommand_with_completion(
            "bot_spawn",
            spawn_fake_player_command,
            "spawns a bot",
            FCVAR_GAMEDLL as i32,
            spawn_fake_player_completion,
            token,
        );
        _ = engine.register_concommand(
            "bot_spawn_many",
            spawn_many_command,
            "queues a number of bots, up to 32",
            FCVAR_GAMEDLL as i32,
            token,
        );

        register_required_convars(engine, token);
        register_debug_concommands(engine, token);
        simple_bot_manager::register_manager_vars(engine, token);
    }

    fn runframe(&self, engine_token: EngineToken) {
        let manager_enabled = self.manager_data.lock().is_enabled();
        if self.pending_spawns.lock().is_empty() && !manager_enabled {
            return;
        }
        if SQVM_SERVER
                .get(engine_token)
                .try_borrow()
                .ok()
                .filter(|sqvm| sqvm.is_some())
                .is_some()
            && unsafe {
                ENGINE_FUNCTIONS
                    .wait()
                    .host_state
                    .as_ref()
                    .map(|state| state.current_state == HostState::Run)
                    .unwrap_or_default()
            }
        {
            let engine = ENGINE_FUNCTIONS.wait();
            if !can_spawn_on_map(engine) || Instant::now() < self.spawn_pacing.lock().next_at {
                return;
            }
            if !clients_ready(engine) {
                return;
            }
            let request = self.pending_spawns.lock().pop_front();
            if let Some(request) = request {
                spawn_fake_player(
                    request.name.unwrap_or_else(get_bot_name),
                    request.team.unwrap_or_else(choose_team),
                    request.sim_type,
                    SERVER_FUNCTIONS.wait(),
                    engine,
                    engine_token,
                );
            } else if manager_enabled
                && let Err(err) = simple_bot_manager::check_player_amount(self, engine_token)
            {
                log::error!("bot manager: {err}");
            }
        }
    }
}

fn can_spawn_on_map(engine: &EngineFunctions) -> bool {
    unsafe { engine.server.as_ref() }
        .filter(|server| matches!(server.m_State, server_state_t::ss_active))
        .and_then(|server| get_c_char_array(&server.m_szMapName))
        .is_some_and(|map| !map.is_empty() && map != "mp_lobby")
}

fn clients_ready(engine: &EngineFunctions) -> bool {
    unsafe { iterate_c_array_sized::<_, 32>(engine.client_array.into()) }
        .all(|client| matches!(client.m_nSignonState, SignonState::FULL | SignonState::NONE))
}

fn with_locked_string_tables<T>(operation: impl FnOnce() -> T) -> T {
    struct Unlock;
    impl Drop for Unlock {
        fn drop(&mut self) {
            unsafe { ENGINE_INTERFACES.wait().engine_server.LockNetworkStringTables(false) };
        }
    }

    unsafe { ENGINE_INTERFACES.wait().engine_server.LockNetworkStringTables(true) };
    let _unlock = Unlock;
    operation()
}

fn prepare_fake_client_persistence(client: &mut CClient) {
    if !client.m_bFakePlayer {
        return;
    }

    // The engine compares all four bytes, even though Northstar exposes the first as an enum.
    let state = std::ptr::from_mut(&mut *client)
        .cast::<u8>()
        .wrapping_add(std::mem::offset_of!(CClient, m_nPersistenceState))
        .cast::<i32>();
    let raw = unsafe { state.read() };
    let ready = PersistenceReady::Ready as i32;
    let remote_ready = PersistenceReady::ReadyRemote as i32;
    let local_state = raw & 0xff;
    if local_state != ready && local_state != remote_ready {
        client.m_PersistenceBuffer.fill(0);
    }
    if raw != ready && raw != remote_ready {
        unsafe { state.write(if local_state == remote_ready { remote_ready } else { ready }) };
    }
}

#[test]
fn fake_client_persistence_normalizes_the_native_word() {
    // CClient contains only raw pointers, scalars and arrays. Zero is valid for both enums.
    let mut client: CClient = unsafe { std::mem::zeroed() };
    client.m_nPersistenceState = PersistenceReady::Ready;
    client.pad_05C0[2] = i8::MIN;
    client.m_PersistenceBuffer[0] = 17;

    prepare_fake_client_persistence(&mut client);
    assert_eq!(client.pad_05C0[2], i8::MIN);

    client.m_bFakePlayer = true;
    prepare_fake_client_persistence(&mut client);
    assert_eq!(client.pad_05C0[..3], [0, 0, 0]);
    assert_eq!(client.m_PersistenceBuffer[0], 17);
}

fn spawn_fake_player(
    name: String,
    team: i32,
    sim_type: Option<i32>,
    server_funcs: &ServerFunctions,
    engine_funcs: &EngineFunctions,
    token: EngineToken,
) -> Option<i32> {
    let plugin = PLUGIN.wait();
    if !can_spawn_on_map(engine_funcs) || !clients_ready(engine_funcs) {
        return None;
    }
    let now = Instant::now();
    {
        let mut pacing = plugin.bots.spawn_pacing.lock();
        if now < pacing.next_at {
            return None;
        }
        pacing.next_at = now + SpawnPacing::INTERVAL;
    }
    let players = unsafe { iterate_c_array_sized::<_, 32>(engine_funcs.client_array.into()) }
        .filter(|c| c.m_nSignonState >= SignonState::CONNECTED)
        .count() as u32;
    let max_players = plugin.bots.spawn_capacity();
    if players >= max_players {
        log::warn!("max players({max_players}) reached({players}) can't add more");
        return None;
    }

    let c_name = try_cstring(&name).ok()?;
    drop(BOT_DATA_MAP.get(token).try_borrow_mut().ok()?);
    let created = with_locked_string_tables(|| {
        let bot = unsafe {
            (engine_funcs.create_fake_client)(
                engine_funcs.server.cast_const(),
                c_name.as_ptr(),
                c"".as_ptr(),
                c"".as_ptr(),
                team,
                0,
            )
        };
        let client = unsafe { bot.cast_mut().as_mut()? };
        if !client.m_bFakePlayer {
            return None;
        }
        prepare_fake_client_persistence(client);
        let handle = client.m_nHandle;
        let slot = (handle as usize)
            .checked_sub(1)
            .filter(|slot| *slot < CLIENT_SLOTS as usize)?;
        let engine_server = ENGINE_INTERFACES.wait().engine_server;
        if !unsafe { engine_server.IsPersitentDataAvailable(slot as u32) } {
            log::warn!(
                "fake client {name} has no persistence in slot {slot} (engine limit {}, signon {:?})",
                unsafe { engine_server.GetServerClientCapacity() },
                client.m_nSignonState,
            );
            unsafe {
                (engine_funcs.cclient_disconnect)(
                    bot.cast_mut(), 1, c"fake client persistence unavailable".as_ptr(),
                )
            };
            return None;
        }
        *BOT_DATA_MAP.get(token).try_borrow_mut().ok()?.get_mut(slot)? = BotData {
            sim_type,
            ..Default::default()
        };
        unsafe { (server_funcs.client_fully_connected)(std::ptr::null(), handle, true) };
        if unsafe { (server_funcs.get_player_by_index)(handle as i32) }.is_null() {
            unsafe {
                (engine_funcs.cclient_disconnect)(
                    bot.cast_mut(),
                    1,
                    c"fake client initialization failed".as_ptr(),
                )
            };
            return None;
        }
        Some((bot, handle, slot))
    });
    let Some((bot, handle, slot)) = created else {
        let delay = plugin.bots.spawn_pacing.lock().record_failure(Instant::now());
        log::warn!(
            "could not initialize fake client {name}; waiting at least {} seconds before another attempt",
            delay.as_secs()
        );
        return None;
    };
    plugin.bots.spawn_pacing.lock().record_success();
    let client = unsafe { bot.as_ref()? };
    log::info!("spawned bot {name} in slot {slot}");

    plugin
        .bots
        .external_simulations
        .simulations
        .read()
        .values()
        .filter_map(|sim| sim.init_func.as_ref())
        .for_each(|init_func| (init_func)(handle - 1, client));

    Some(handle as i32)
}

fn get_bot_name() -> String {
    let mut next_names = PLUGIN.wait().bots.next_bot_names.lock();
    let bot_names = PLUGIN.wait().bots.generic_bot_names.lock();
    let mut rng = rand::thread_rng();

    let engine = ENGINE_FUNCTIONS.wait();
    let in_use = |name: &str| unsafe {
        iterate_c_array_sized::<_, 32>(engine.client_array.into()).any(|client| {
            client.m_nSignonState != SignonState::NONE
                && get_c_char_array(&client.m_szServerName)
                    .is_some_and(|existing| existing.eq_ignore_ascii_case(name))
        })
    };
    next_names.retain(|name| !in_use(name));
    if next_names.is_empty() {
        next_names.extend_from_slice(bot_names.as_slice());
        next_names.retain(|name| !in_use(name));
    };

    match next_names
        .is_empty()
        .not()
        .then(|| rng.gen_range(0..next_names.len()))
        .map(|i| next_names.swap_remove(i))
    {
        Some(name) => name,
        None => (1..).map(|id| format!("rover_{id}"))
            .find(|name| !in_use(name)).unwrap_or_default(),
    }
}

#[rrplug::concommand]
fn spawn_fake_player_command(command: CCommandResult) {
    let args = command.get_args();
    queue_spawn(SpawnRequest {
        name: args.first().filter(|name| !name.is_empty()).cloned(),
        team: args.get(1).and_then(|team| team.parse().ok()),
        sim_type: args.get(2).and_then(|ai| ai.parse().ok()),
    });
}

fn queue_spawn(request: SpawnRequest) {
    let mut pending = PLUGIN.wait().bots.pending_spawns.lock();
    if pending.len() < CLIENT_SLOTS as usize {
        pending.push_back(request);
    }
}

#[rrplug::concommand]
fn spawn_many_command(command: CCommandResult) {
    let Some(count) = command.get_args().first().and_then(|count| count.parse::<u32>().ok()) else {
        log::warn!("usage: bot_spawn_many <count>");
        return;
    };
    for _ in 0..count.min(CLIENT_SLOTS) {
        queue_spawn(SpawnRequest { name: None, team: None, sim_type: None });
    }
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotQueueSpawn")]
fn bot_queue_spawn(name: String) {
    queue_spawn(SpawnRequest { name: (!name.is_empty()).then_some(name), team: None, sim_type: None });
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotRecordPrivateLobby")]
fn bot_record_private_lobby(private: bool) {
    PLUGIN.wait().bots.private_lobby_pending.store(private, Ordering::Relaxed);
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotTakePrivateLobby")]
fn bot_take_private_lobby() -> bool {
    PLUGIN.wait().bots.private_lobby_pending.swap(false, Ordering::Relaxed)
}

#[rrplug::completion]
fn spawn_fake_player_completion(current: CurrentCommand, suggestions: CommandCompletion) -> i32 {
    let Some((name, team)) = current.partial.split_once(' ') else {
        _ = suggestions.push(&format!("{} {}", current.cmd, current.partial));
        _ = suggestions.push(&format!("{} bot_name", current.cmd));
        return suggestions.commands_used();
    };

    let Some((prev_team, _cmd_type)) = team.split_once(' ') else {
        if team.starts_with('i') {
            _ = suggestions.push(&format!("{} {} 2", current.cmd, name));
        } else if team.starts_with('m') {
            _ = suggestions.push(&format!("{} {} 3", current.cmd, name));
        } else {
            _ = suggestions.push(&format!("{} {} 2", current.cmd, name));
            _ = suggestions.push(&format!("{} {} 3", current.cmd, name));
        }

        return suggestions.commands_used();
    };

    (0..=12).for_each(|i| {
        _ = suggestions.push(&format!("{} {} {} {}", current.cmd, name, prev_team, i))
    });

    suggestions.commands_used()
}

fn choose_team_normal() -> i32 {
    let server = SERVER_FUNCTIONS.wait();
    let mut population = [0; 2];
    for index in 1..=CLIENT_SLOTS as i32 {
        if let Some(player) = unsafe { (server.get_player_by_index)(index).as_ref() }
            && matches!(player.m_iTeamNum, 2 | 3)
        {
            population[(player.m_iTeamNum - 2) as usize] += 1;
        }
    }
    if population[0] <= population[1] { 2 } else { 3 }
}

fn choose_team_ffa(max_teams: u32) -> i32 {
    const FIRST_FFA_TEAM: i32 = 4;
    let server = SERVER_FUNCTIONS.wait();
    let mut population = [0; CLIENT_SLOTS as usize];
    let teams = max_teams.min(CLIENT_SLOTS) as usize;
    for index in 1..=CLIENT_SLOTS as i32 {
        if let Some(player) = unsafe { (server.get_player_by_index)(index).as_ref() }
            && let Ok(team) = usize::try_from(player.m_iTeamNum - FIRST_FFA_TEAM)
            && team < teams
        {
            population[team] += 1;
        }
    }
    population[..teams].iter().enumerate().min_by_key(|(_, count)| **count)
        .map_or(FIRST_FFA_TEAM, |(team, _)| FIRST_FFA_TEAM + team as i32)
}

fn choose_team() -> i32 {
    let max_teams = PLUGIN.wait().bots.max_teams.load(Ordering::Acquire);

    if max_teams > 2 {
        choose_team_ffa(max_teams)
    } else {
        choose_team_normal()
    }
}

#[rrplug::convar]
fn bot_names_changed() {
    let Some(value) = BOT_NAMES_CONVAR.get().and_then(|convar| convar.get_value_str().ok()) else {
        return;
    };
    let mut names = Vec::<String>::new();
    for name in value.split(',').map(str::trim).filter(|name| valid_bot_name(name)) {
        if !names.iter().any(|existing| existing.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    }
    let bots = &PLUGIN.wait().bots;
    bots.next_bot_names.lock().clear();
    *bots.generic_bot_names.lock() = names;
}

fn valid_bot_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() < 256
        && name.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ')
}

#[rrplug::convar]
fn clang_tag_changed() {
    let new_clan_tag = match CLAN_TAG_CONVAR.wait().get_value_str() {
        Ok(c) => c.to_string(),
        Err(err) => return err.log(),
    };

    let mut clan_tag = PLUGIN.wait().bots.clang_tag.lock();
    *clan_tag = new_clan_tag;
}
#[rrplug::convar]
fn aim_penalty_changed() -> Option<()> {
    AIM_PENALTY_VALUE.store(
        BASE_AIM_PENALTY
            .get()
            .map(|convar| convar.get_value_i32())?,
        Ordering::Relaxed,
    );

    None
}

// stub function for now
#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetTitan")]
fn bot_set_titan(_bot: Option<&mut CPlayer>, _titan: String) -> Option<()> {
    None
}

fn bot_slot(player: &CPlayer) -> Option<usize> {
    let engine = ENGINE_FUNCTIONS.get()?;
    let server = SERVER_FUNCTIONS.get()?;
    unsafe { iterate_c_array_sized::<_, 32>(engine.client_array.into()) }
        .enumerate()
        .find(|(index, client)| {
            client.m_bFakePlayer && client.m_nSignonState >= SignonState::CONNECTED
                && std::ptr::eq((unsafe { (server.get_player_by_index)(*index as i32 + 1) }).cast_const(), player)
        })
        .and_then(|(_, client)| (client.m_nHandle as usize).checked_sub(1))
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetTargetPos")]
fn bot_set_target_pos(bot: Option<&mut CPlayer>, target: Vector3) -> Option<()> {
    let slot = bot_slot(bot?)?;
    let mut data_maps = BOT_DATA_MAP.get(engine_token).try_borrow_mut().ok()?;
    let bot_data = data_maps.get_mut(slot)?;

    bot_data.target_pos = target;

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetBatteryState")]
fn bot_set_battery_state(bot: Option<&mut CPlayer>, carrying: bool) -> Option<()> {
    let slot = bot_slot(bot?)?;
    let mut data = BOT_DATA_MAP.get(engine_token).try_borrow_mut().ok()?;
    data.get_mut(slot)?.carrying_battery = carrying;
    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetSimulationType")]
fn bot_set_sim_type(bot: Option<&mut CPlayer>, sim_type: i32) -> Option<()> {
    let slot = bot_slot(bot?)?;
    let mut data_maps = BOT_DATA_MAP.get(engine_token).try_borrow_mut().ok()?;
    let bot_data = data_maps.get_mut(slot)?;

    if sim_type >= 0 {
        bot_data.sim_type = Some(sim_type);
    } else {
        bot_data.sim_type = None;
    }

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSpawn")]
fn bot_spawn(bot_name: String) -> Option<&'static CBaseEntity> {
    spawn_fake_player(
        bot_name.is_empty().then(get_bot_name).unwrap_or(bot_name),
        choose_team(),
        None,
        SERVER_FUNCTIONS.wait(),
        ENGINE_FUNCTIONS.wait(),
        engine_token,
    )
    .and_then(|index| unsafe {
        (SERVER_FUNCTIONS.wait().get_player_by_index)(index)
            .as_ref()
            .map(|e| nudge_type::<&CBaseEntity>(e))
    })
}

#[rrplug::sqfunction(VM = "Server", ExportName = "AddBotName")]
fn add_bot_name(name: String) {
    let mut names = PLUGIN.wait().bots.generic_bot_names.lock();
    if valid_bot_name(&name) && !names.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
        names.push(name);
    }
}

#[rrplug::sqfunction(VM = "Server", ExportName = "ClearBotNames")]
fn clear_bot_names() {
    PLUGIN.wait().bots.next_bot_names.lock().clear();
    let mut names = PLUGIN.wait().bots.generic_bot_names.lock();
    names.clear();
}

#[rrplug::sqfunction(VM = "Server", ExportName = "RememberNameOverride")]
fn remember_name_override(
    player: Option<&mut CPlayer>,
    name: String,
    clan_tag: String,
) -> Option<()> {
    let engine = ENGINE_FUNCTIONS.get()?;
    let client = unsafe {
        std::slice::from_raw_parts(
            engine.client_array,
            engine.globals.as_ref()?.maxClients as usize,
        )
        .get(get_player_index(player?))?
    };

    *PLUGIN
        .wait()
        .bots
        .player_names
        .lock()
        .entry(client.m_UID)
        .or_default() = (name, clan_tag);

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "RememberNameOverrideUid")]
fn remember_name_override_uid(uid: String, name: String, clan_tag: String) -> Option<()> {
    *PLUGIN
        .wait()
        .bots
        .player_names
        .lock()
        .entry(std::array::from_fn(|i| {
            uid.as_bytes().get(i).copied().unwrap_or(0) as i8
        }))
        .or_default() = (name, clan_tag);

    None
}
