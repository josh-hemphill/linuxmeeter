//! Local desktop controls. Only Settings is persistent. File contents,
//! network endpoints and momentary permissions never enter a profile.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub pads: Vec<Pad>,
    pub talk: Vec<StripId>,
    /// Wait for the profile's selected sink instead of following a card fallback.
    pub exact_outputs: Vec<BusId>,
    pub delays: BTreeMap<BusId, u16>,
    pub deess: Vec<StripId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    pub name: String,
    /// Retain the mix for inspection, but never recall it onto a reused ID.
    #[serde(default)]
    pub retired: bool,
    pub inputs: Vec<Input>,
    pub buses: Vec<BusId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub id: StripId,
    pub label: String,
    pub kind: StripKind,
    pub routes: Vec<BusId>,
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub settings: Settings,
    pub exact: bool,
    pub transmitting: bool,
    pub sessions: BTreeMap<String, String>,
    pub notice: Option<String>,
    pub recording_buses: Vec<BusId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<(String, String)>,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Effect {
    Echo,
    Room,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Rename {
        from: String,
        to: String,
    },
    Exact {
        name: String,
    },
    SavePad {
        name: String,
    },
    DeletePad {
        name: String,
    },
    RunPad {
        name: String,
    },
    Arm {
        strip: StripId,
        on: bool,
    },
    Press {
        token: u32,
    },
    Renew {
        token: u32,
    },
    Release,
    Gain {
        target: Target,
        db: f32,
    },
    Route {
        strip: StripId,
        bus: BusId,
        on: bool,
    },
    Solo {
        strip: StripId,
        on: bool,
    },
    StopAll,
    ExactOutput {
        bus: BusId,
        on: bool,
    },
    Delay {
        bus: BusId,
        ms: u16,
    },
    Deess {
        strip: StripId,
        on: bool,
    },
    Listen {
        source: BusId,
        output: BusId,
    },
    Return {
        effect: Effect,
        inputs: Vec<StripId>,
        outputs: Vec<BusId>,
        level: i16,
    },
    Send {
        bus: BusId,
        address: String,
        port: u16,
        name: String,
    },
    Receive {
        sender: String,
        listen: String,
        port: u16,
        name: String,
    },
    RouteReceiver {
        output: Option<BusId>,
    },
    Stop {
        session: String,
    },
}

#[derive(Debug, Clone)]
pub enum Request {
    Room {
        action: Action,
        file: std::sync::Arc<std::fs::File>,
    },
    Action(Action),
    Play {
        pcm: std::sync::Arc<[u8]>,
        outputs: Vec<BusId>,
        gain: i16,
    },
}

impl Status {
    pub fn empty(&self) -> bool {
        self == &Self::default()
    }
}
