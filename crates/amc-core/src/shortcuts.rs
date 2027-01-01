use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Context in which a keyboard shortcut is active (mirrors Swift `ShortcutRegistry.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShortcutScope {
    Global,
    Preview,
    Fullscreen,
}

impl ShortcutScope {
    pub const ALL: &'static [Self] = &[Self::Global, Self::Preview, Self::Fullscreen];

    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Main Window",
            Self::Preview => "Preview & Trim",
            Self::Fullscreen => "Fullscreen Player",
        }
    }
}

/// Which binding slot of a command is being edited (SwiftUI supports up to 2 bindings per command).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShortcutSlot {
    Primary,
    Secondary,
}

/// Bindable application commands across global, preview/trim, and fullscreen scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShortcutCommand {
    // Global commands
    OpenFiles,
    ImportCameraCard,
    StartOrCancelConversion,
    TogglePresetQuickSelect,
    ToggleSettings,
    ToggleInspector,
    ToggleWatchDrawer,
    FocusSearch,
    CycleQueueSort,
    ToggleDateTag,
    OpenQuickUrlOverlay,
    NextTip,
    NewEncodingGroup,
    GroupSelected,
    ToggleMuteSelected,
    OpenTrimPreview,
    OpenFullscreen,
    OpenTimecode,
    OpenAudioRouting,
    OpenMetadata,
    OpenCropMode,
    SelectOutputFolder,
    ToggleMerge,
    ResetSelected,
    ResetAll,
    DeselectAll,
    RemoveSelected,
    ToggleUpload,
    ToggleSourceUpload,
    ToggleTranscription,
    ToggleAutoEncode,
    OpenCapture,
    ShowShortcuts,
    ToggleWatchFolder,
    // Preview & Trim commands
    PreviewPlayPause,
    PreviewStepBack,
    PreviewStepForward,
    PreviewStepBack10,
    PreviewStepForward10,
    PreviewSetIn,
    PreviewSetOut,
    PreviewClearIn,
    PreviewClearOut,
    PreviewClearTrim,
    PreviewJumpToIn,
    PreviewJumpToOut,
    PreviewShuttleReverse,
    PreviewShuttlePause,
    PreviewShuttleForward,
    PreviewSlowReverse,
    PreviewSlowForward,
    PreviewToggleLoop,
    PreviewCycleTimecode,
    PreviewJumpTimecode,
    PreviewToggleCropMode,
    PreviewResetCrop,
    PreviewPrevKeyframe,
    PreviewNextKeyframe,
    PreviewSnapTrimKeyframes,
    PreviewScreenshot,
    PreviewToggleFullscreen,
    PreviewToggleMute,
    // Fullscreen commands
    FullscreenPlayPause,
    FullscreenStepBack,
    FullscreenStepForward,
    FullscreenSetIn,
    FullscreenSetOut,
    FullscreenClearIn,
    FullscreenClearOut,
    FullscreenClearTrim,
    FullscreenJumpToIn,
    FullscreenJumpToOut,
    FullscreenShuttleReverse,
    FullscreenShuttlePause,
    FullscreenShuttleForward,
    FullscreenSlowReverse,
    FullscreenSlowForward,
    FullscreenToggleLoop,
    FullscreenCycleTimecode,
    FullscreenJumpTimecode,
    FullscreenToggleHud,
    FullscreenAddMarker,
    FullscreenToggleMute,
    FullscreenVolumeUp,
    FullscreenVolumeDown,
    FullscreenScreenshot,
    FullscreenExit,
}

impl ShortcutCommand {
    pub const ALL: &'static [Self] = &[
        // Global
        Self::OpenFiles,
        Self::ImportCameraCard,
        Self::StartOrCancelConversion,
        Self::TogglePresetQuickSelect,
        Self::ToggleSettings,
        Self::ToggleInspector,
        Self::ToggleWatchDrawer,
        Self::FocusSearch,
        Self::CycleQueueSort,
        Self::ToggleDateTag,
        Self::OpenQuickUrlOverlay,
        Self::NextTip,
        Self::NewEncodingGroup,
        Self::GroupSelected,
        Self::ToggleMuteSelected,
        Self::OpenTrimPreview,
        Self::OpenFullscreen,
        Self::OpenTimecode,
        Self::OpenAudioRouting,
        Self::OpenMetadata,
        Self::OpenCropMode,
        Self::SelectOutputFolder,
        Self::ToggleMerge,
        Self::ResetSelected,
        Self::ResetAll,
        Self::DeselectAll,
        Self::RemoveSelected,
        Self::ToggleUpload,
        Self::ToggleSourceUpload,
        Self::ToggleTranscription,
        Self::ToggleAutoEncode,
        Self::OpenCapture,
        Self::ShowShortcuts,
        Self::ToggleWatchFolder,
        // Preview & Trim
        Self::PreviewPlayPause,
        Self::PreviewStepBack,
        Self::PreviewStepForward,
        Self::PreviewStepBack10,
        Self::PreviewStepForward10,
        Self::PreviewSetIn,
        Self::PreviewSetOut,
        Self::PreviewClearIn,
        Self::PreviewClearOut,
        Self::PreviewClearTrim,
        Self::PreviewJumpToIn,
        Self::PreviewJumpToOut,
        Self::PreviewShuttleReverse,
        Self::PreviewShuttlePause,
        Self::PreviewShuttleForward,
        Self::PreviewSlowReverse,
        Self::PreviewSlowForward,
        Self::PreviewToggleLoop,
        Self::PreviewCycleTimecode,
        Self::PreviewJumpTimecode,
        Self::PreviewToggleCropMode,
        Self::PreviewResetCrop,
        Self::PreviewPrevKeyframe,
        Self::PreviewNextKeyframe,
        Self::PreviewSnapTrimKeyframes,
        Self::PreviewScreenshot,
        Self::PreviewToggleFullscreen,
        Self::PreviewToggleMute,
        // Fullscreen
        Self::FullscreenPlayPause,
        Self::FullscreenStepBack,
        Self::FullscreenStepForward,
        Self::FullscreenSetIn,
        Self::FullscreenSetOut,
        Self::FullscreenClearIn,
        Self::FullscreenClearOut,
        Self::FullscreenClearTrim,
        Self::FullscreenJumpToIn,
        Self::FullscreenJumpToOut,
        Self::FullscreenShuttleReverse,
        Self::FullscreenShuttlePause,
        Self::FullscreenShuttleForward,
        Self::FullscreenSlowReverse,
        Self::FullscreenSlowForward,
        Self::FullscreenToggleLoop,
        Self::FullscreenCycleTimecode,
        Self::FullscreenJumpTimecode,
        Self::FullscreenToggleHud,
        Self::FullscreenAddMarker,
        Self::FullscreenToggleMute,
        Self::FullscreenVolumeUp,
        Self::FullscreenVolumeDown,
        Self::FullscreenScreenshot,
        Self::FullscreenExit,
    ];

    pub fn scope(self) -> ShortcutScope {
        match self {
            Self::OpenFiles
            | Self::ImportCameraCard
            | Self::StartOrCancelConversion
            | Self::TogglePresetQuickSelect
            | Self::ToggleSettings
            | Self::ToggleInspector
            | Self::ToggleWatchDrawer
            | Self::FocusSearch
            | Self::CycleQueueSort
            | Self::ToggleDateTag
            | Self::OpenQuickUrlOverlay
            | Self::NextTip
            | Self::NewEncodingGroup
            | Self::GroupSelected
            | Self::ToggleMuteSelected
            | Self::OpenTrimPreview
            | Self::OpenFullscreen
            | Self::OpenTimecode
            | Self::OpenAudioRouting
            | Self::OpenMetadata
            | Self::OpenCropMode
            | Self::SelectOutputFolder
            | Self::ToggleMerge
            | Self::ResetSelected
            | Self::ResetAll
            | Self::DeselectAll
            | Self::RemoveSelected
            | Self::ToggleUpload
            | Self::ToggleSourceUpload
            | Self::ToggleTranscription
            | Self::ToggleAutoEncode
            | Self::OpenCapture
            | Self::ShowShortcuts
            | Self::ToggleWatchFolder => ShortcutScope::Global,
            Self::PreviewPlayPause
            | Self::PreviewStepBack
            | Self::PreviewStepForward
            | Self::PreviewStepBack10
            | Self::PreviewStepForward10
            | Self::PreviewSetIn
            | Self::PreviewSetOut
            | Self::PreviewClearIn
            | Self::PreviewClearOut
            | Self::PreviewClearTrim
            | Self::PreviewJumpToIn
            | Self::PreviewJumpToOut
            | Self::PreviewShuttleReverse
            | Self::PreviewShuttlePause
            | Self::PreviewShuttleForward
            | Self::PreviewSlowReverse
            | Self::PreviewSlowForward
            | Self::PreviewToggleLoop
            | Self::PreviewCycleTimecode
            | Self::PreviewJumpTimecode
            | Self::PreviewToggleCropMode
            | Self::PreviewResetCrop
            | Self::PreviewPrevKeyframe
            | Self::PreviewNextKeyframe
            | Self::PreviewSnapTrimKeyframes
            | Self::PreviewScreenshot
            | Self::PreviewToggleFullscreen
            | Self::PreviewToggleMute => ShortcutScope::Preview,
            Self::FullscreenPlayPause
            | Self::FullscreenStepBack
            | Self::FullscreenStepForward
            | Self::FullscreenSetIn
            | Self::FullscreenSetOut
            | Self::FullscreenClearIn
            | Self::FullscreenClearOut
            | Self::FullscreenClearTrim
            | Self::FullscreenJumpToIn
            | Self::FullscreenJumpToOut
            | Self::FullscreenShuttleReverse
            | Self::FullscreenShuttlePause
            | Self::FullscreenShuttleForward
            | Self::FullscreenSlowReverse
            | Self::FullscreenSlowForward
            | Self::FullscreenToggleLoop
            | Self::FullscreenCycleTimecode
            | Self::FullscreenJumpTimecode
            | Self::FullscreenToggleHud
            | Self::FullscreenAddMarker
            | Self::FullscreenToggleMute
            | Self::FullscreenVolumeUp
            | Self::FullscreenVolumeDown
            | Self::FullscreenScreenshot
            | Self::FullscreenExit => ShortcutScope::Fullscreen,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenFiles => "Add Files to Queue",
            Self::ImportCameraCard => "Import Memory Card",
            Self::StartOrCancelConversion => "Start / Cancel Conversion",
            Self::TogglePresetQuickSelect => "Preset Quick-Select Overlay",
            Self::ToggleSettings => "Open / Close Settings",
            Self::ToggleInspector => "Toggle Clip Inspector",
            Self::ToggleWatchDrawer => "Toggle Watch Folder Drawer",
            Self::FocusSearch => "Search / Filter Queue & Metadata",
            Self::CycleQueueSort => "Cycle Queue Sort Mode",
            Self::ToggleDateTag => "Toggle Date Tag on Selected Clip",
            Self::OpenQuickUrlOverlay => "Quick Download URL Overlay",
            Self::NextTip => "Show Next Workflow Tip",
            Self::NewEncodingGroup => "New Encoding Group",
            Self::GroupSelected => "Group Selected Clips",
            Self::ToggleMuteSelected => "Mute / Unmute Selected Clip",
            Self::OpenTrimPreview => "Open Trim & Preview",
            Self::OpenFullscreen => "Open Fullscreen Player",
            Self::OpenTimecode => "Open Timecode Override",
            Self::OpenAudioRouting => "Open Audio Routing",
            Self::OpenMetadata => "Open Metadata Viewer",
            Self::OpenCropMode => "Open Crop Tool",
            Self::SelectOutputFolder => "Select Output Folder",
            Self::ToggleMerge => "Open Merge / Stitching Timeline",
            Self::ResetSelected => "Reset Conversion Status of Selected Items",
            Self::ResetAll => "Reset Conversion Status of All Items",
            Self::DeselectAll => "Deselect All Items",
            Self::RemoveSelected => "Remove Selected Items from Queue",
            Self::ToggleUpload => "Toggle Upload on Selected Items",
            Self::ToggleSourceUpload => "Toggle Source File Upload on Selected Items",
            Self::ToggleTranscription => "Toggle Transcription on Selected Items",
            Self::ToggleAutoEncode => "Toggle Auto-Encode on Selected Downloads",
            Self::OpenCapture => "Open Capture Mode",
            Self::ShowShortcuts => "Open Shortcuts Settings",
            Self::ToggleWatchFolder => "Toggle Watch Folder Mode",
            Self::PreviewPlayPause => "Play / Pause",
            Self::PreviewStepBack => "Step Frame Back",
            Self::PreviewStepForward => "Step Frame Forward",
            Self::PreviewStepBack10 => "Step Back 10 Frames",
            Self::PreviewStepForward10 => "Step Forward 10 Frames",
            Self::PreviewSetIn => "Set Trim In Point",
            Self::PreviewSetOut => "Set Trim Out Point",
            Self::PreviewClearIn => "Clear Trim In Point",
            Self::PreviewClearOut => "Clear Trim Out Point",
            Self::PreviewClearTrim => "Clear Trim In/Out",
            Self::PreviewJumpToIn => "Jump to Trim In Point",
            Self::PreviewJumpToOut => "Jump to Trim Out Point",
            Self::PreviewShuttleReverse => "Shuttle Reverse (J)",
            Self::PreviewShuttlePause => "Shuttle Pause (K)",
            Self::PreviewShuttleForward => "Shuttle Forward (L)",
            Self::PreviewSlowReverse => "Slow Reverse Shuttle",
            Self::PreviewSlowForward => "Slow Forward Shuttle",
            Self::PreviewToggleLoop => "Toggle Trim Loop",
            Self::PreviewCycleTimecode => "Cycle Timecode Display Mode",
            Self::PreviewJumpTimecode => "Jump to Timecode",
            Self::PreviewToggleCropMode => "Toggle Crop Edit Mode",
            Self::PreviewResetCrop => "Reset Crop",
            Self::PreviewPrevKeyframe => "Jump to Previous Keyframe",
            Self::PreviewNextKeyframe => "Jump to Next Keyframe",
            Self::PreviewSnapTrimKeyframes => "Snap Trim to Keyframes",
            Self::PreviewScreenshot => "Capture Still Screenshot",
            Self::PreviewToggleFullscreen => "Open Fullscreen Player",
            Self::PreviewToggleMute => "Toggle Mute",
            Self::FullscreenPlayPause => "Play / Pause",
            Self::FullscreenStepBack => "Step Frame Back",
            Self::FullscreenStepForward => "Step Frame Forward",
            Self::FullscreenSetIn => "Set Trim In Point",
            Self::FullscreenSetOut => "Set Trim Out Point",
            Self::FullscreenClearIn => "Clear Trim In Point",
            Self::FullscreenClearOut => "Clear Trim Out Point",
            Self::FullscreenClearTrim => "Clear Trim In/Out",
            Self::FullscreenJumpToIn => "Jump to Trim In Point",
            Self::FullscreenJumpToOut => "Jump to Trim Out Point",
            Self::FullscreenShuttleReverse => "Shuttle Reverse (J)",
            Self::FullscreenShuttlePause => "Shuttle Pause (K)",
            Self::FullscreenShuttleForward => "Shuttle Forward (L)",
            Self::FullscreenSlowReverse => "Slow Reverse Shuttle",
            Self::FullscreenSlowForward => "Slow Forward Shuttle",
            Self::FullscreenToggleLoop => "Toggle Loop",
            Self::FullscreenCycleTimecode => "Cycle Timecode Display Mode",
            Self::FullscreenJumpTimecode => "Jump to Timecode",
            Self::FullscreenToggleHud => "Toggle Timecode HUD",
            Self::FullscreenAddMarker => "Add Timeline Marker",
            Self::FullscreenToggleMute => "Toggle Mute",
            Self::FullscreenVolumeUp => "Volume Up (+10%)",
            Self::FullscreenVolumeDown => "Volume Down (-10%)",
            Self::FullscreenScreenshot => "Capture Still Screenshot",
            Self::FullscreenExit => "Close Fullscreen Player",
        }
    }

    pub fn default_binding(self) -> KeyBinding {
        match self {
            Self::OpenFiles => KeyBinding::primary("o"),
            Self::ImportCameraCard => KeyBinding::new("i", true, false, true),
            Self::StartOrCancelConversion => KeyBinding::primary("enter"),
            Self::TogglePresetQuickSelect => KeyBinding::primary("p"),
            Self::ToggleSettings => KeyBinding::primary(","),
            Self::ToggleInspector => KeyBinding::primary("i"),
            Self::ToggleWatchDrawer => KeyBinding::primary("w"),
            Self::FocusSearch => KeyBinding::primary("f"),
            Self::CycleQueueSort => KeyBinding::alt("s"),
            Self::ToggleDateTag => KeyBinding::alt("d"),
            Self::OpenQuickUrlOverlay => KeyBinding::primary("d"),
            // Swift: ⌃R (⌘R resets the selection). Ctrl is the only primary modifier on Linux,
            // so the tip moves to Alt+R, like ⌃S/⌃D → Alt+S/Alt+D, and Ctrl+R resets.
            Self::NextTip => KeyBinding::alt("r"),
            Self::NewEncodingGroup => KeyBinding::primary("n"),
            Self::GroupSelected => KeyBinding::primary("g"),
            Self::ToggleMuteSelected => KeyBinding::primary("m"),
            Self::OpenTrimPreview => KeyBinding::primary("t"),
            Self::OpenFullscreen => KeyBinding::new("f", true, false, true),
            Self::OpenTimecode => KeyBinding::alt("t"),
            Self::OpenAudioRouting => KeyBinding::alt("a"),
            Self::OpenMetadata => KeyBinding::alt("i"),
            Self::OpenCropMode => KeyBinding::alt("c"),
            Self::SelectOutputFolder => KeyBinding::alt("f"),
            Self::ToggleMerge => KeyBinding::alt("m"),
            Self::ResetSelected => KeyBinding::primary("r"),
            Self::ResetAll => KeyBinding::new("r", true, false, true),
            Self::DeselectAll => KeyBinding::new("a", true, false, true),
            Self::RemoveSelected => KeyBinding::plain("backspace"),
            Self::ToggleUpload => KeyBinding::primary("u"),
            Self::ToggleSourceUpload => KeyBinding::new("u", true, true, false),
            Self::ToggleTranscription => KeyBinding::new("t", true, true, false),
            Self::ToggleAutoEncode => KeyBinding::primary("e"),
            Self::OpenCapture => KeyBinding::new("c", true, false, true),
            Self::ShowShortcuts => KeyBinding::primary("k"),
            Self::ToggleWatchFolder => KeyBinding::alt("w"),
            Self::PreviewPlayPause => KeyBinding::plain("space"),
            Self::PreviewStepBack => KeyBinding::plain("left"),
            Self::PreviewStepForward => KeyBinding::plain("right"),
            Self::PreviewStepBack10 => KeyBinding::plain("up"),
            Self::PreviewStepForward10 => KeyBinding::plain("down"),
            Self::PreviewSetIn => KeyBinding::plain("i"),
            Self::PreviewSetOut => KeyBinding::plain("o"),
            Self::PreviewClearIn => KeyBinding::alt("i"),
            Self::PreviewClearOut => KeyBinding::alt("o"),
            Self::PreviewClearTrim => KeyBinding::alt("x"),
            Self::PreviewJumpToIn => KeyBinding::shift("i"),
            Self::PreviewJumpToOut => KeyBinding::shift("o"),
            Self::PreviewShuttleReverse => KeyBinding::plain("j"),
            Self::PreviewShuttlePause => KeyBinding::plain("k"),
            Self::PreviewShuttleForward => KeyBinding::plain("l"),
            Self::PreviewSlowReverse => KeyBinding::alt("j"),
            Self::PreviewSlowForward => KeyBinding::alt("l"),
            Self::PreviewToggleLoop => KeyBinding::shift("l"),
            Self::PreviewCycleTimecode => KeyBinding::plain("t"),
            Self::PreviewJumpTimecode => KeyBinding::plain("g"),
            Self::PreviewToggleCropMode => KeyBinding::plain("c"),
            Self::PreviewResetCrop => KeyBinding::plain("r"),
            Self::PreviewPrevKeyframe => KeyBinding::plain("["),
            Self::PreviewNextKeyframe => KeyBinding::plain("]"),
            Self::PreviewSnapTrimKeyframes => KeyBinding::shift("k"),
            Self::PreviewScreenshot => KeyBinding::plain("s"),
            Self::PreviewToggleFullscreen => KeyBinding::plain("f"),
            Self::PreviewToggleMute => KeyBinding::plain("m"),
            Self::FullscreenPlayPause => KeyBinding::plain("space"),
            Self::FullscreenStepBack => KeyBinding::plain("left"),
            Self::FullscreenStepForward => KeyBinding::plain("right"),
            Self::FullscreenSetIn => KeyBinding::plain("i"),
            Self::FullscreenSetOut => KeyBinding::plain("o"),
            Self::FullscreenClearIn => KeyBinding::alt("i"),
            Self::FullscreenClearOut => KeyBinding::alt("o"),
            Self::FullscreenClearTrim => KeyBinding::alt("x"),
            Self::FullscreenJumpToIn => KeyBinding::shift("i"),
            Self::FullscreenJumpToOut => KeyBinding::shift("o"),
            Self::FullscreenShuttleReverse => KeyBinding::plain("j"),
            Self::FullscreenShuttlePause => KeyBinding::plain("k"),
            Self::FullscreenShuttleForward => KeyBinding::plain("l"),
            Self::FullscreenSlowReverse => KeyBinding::alt("j"),
            Self::FullscreenSlowForward => KeyBinding::alt("l"),
            Self::FullscreenToggleLoop => KeyBinding::shift("l"),
            Self::FullscreenCycleTimecode => KeyBinding::plain("t"),
            Self::FullscreenJumpTimecode => KeyBinding::plain("g"),
            Self::FullscreenToggleHud => KeyBinding::plain("h"),
            Self::FullscreenAddMarker => KeyBinding::shift("m"),
            Self::FullscreenToggleMute => KeyBinding::plain("m"),
            Self::FullscreenVolumeUp => KeyBinding::plain("up"),
            Self::FullscreenVolumeDown => KeyBinding::plain("down"),
            Self::FullscreenScreenshot => KeyBinding::plain("s"),
            Self::FullscreenExit => KeyBinding::plain("escape"),
        }
    }

    /// Optional built-in secondary shortcut for commands that ship with an alternate binding
    /// (preserves SwiftUI parity + legacy Rust shortcuts simultaneously).
    pub fn default_secondary_binding(self) -> Option<KeyBinding> {
        match self {
            Self::PreviewClearTrim | Self::FullscreenClearTrim => Some(KeyBinding::shift("x")),
            Self::PreviewSlowReverse | Self::FullscreenSlowReverse => Some(KeyBinding::shift("j")),
            Self::FullscreenExit => Some(KeyBinding::plain("f")),
            // Swift `removeSelected`: ⌫ and ⌘⌫.
            Self::RemoveSelected => Some(KeyBinding::primary("backspace")),
            _ => None,
        }
    }
}

/// Platform-portable keystroke specification (`primary` matches Ctrl on Linux/Windows or Cmd on macOS).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyBinding {
    pub key: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
}

impl KeyBinding {
    pub fn plain(key: impl Into<String>) -> Self {
        Self {
            key: normalize_key(&key.into()),
            primary: false,
            alt: false,
            shift: false,
        }
    }

    pub fn primary(key: impl Into<String>) -> Self {
        Self {
            key: normalize_key(&key.into()),
            primary: true,
            alt: false,
            shift: false,
        }
    }

    pub fn alt(key: impl Into<String>) -> Self {
        Self {
            key: normalize_key(&key.into()),
            primary: false,
            alt: true,
            shift: false,
        }
    }

    pub fn shift(key: impl Into<String>) -> Self {
        Self {
            key: normalize_key(&key.into()),
            primary: false,
            alt: false,
            shift: true,
        }
    }

    pub fn new(key: impl Into<String>, primary: bool, alt: bool, shift: bool) -> Self {
        Self {
            key: normalize_key(&key.into()),
            primary,
            alt,
            shift,
        }
    }

    /// Matches a normalized keystroke event `(key, primary_mod, alt_mod, shift_mod)`.
    pub fn matches(&self, key: &str, primary: bool, alt: bool, shift: bool) -> bool {
        if self.primary != primary || self.alt != alt {
            return false;
        }
        let norm = normalize_key(key);
        // Punctuation keys like `[` or `,` may implicitly report shift on some layouts; require exact shift for letters/named keys.
        let is_symbol = norm.len() == 1 && !norm.chars().all(|c| c.is_ascii_alphanumeric());
        if !is_symbol && self.shift != shift {
            return false;
        }
        self.key == norm
    }

    /// Human-readable display label (e.g. `Ctrl+Shift+K`, `Space`, `←`).
    pub fn display_label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.primary {
            #[cfg(target_os = "macos")]
            parts.push("⌘".to_string());
            #[cfg(not(target_os = "macos"))]
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            #[cfg(target_os = "macos")]
            parts.push("⌥".to_string());
            #[cfg(not(target_os = "macos"))]
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        parts.push(pretty_key_name(&self.key));
        parts.join("+")
    }
}

/// Maps single non-Latin keyboard layout characters (Russian ЙЦУКЕН, Greek, Arabic)
/// and French AZERTY unshifted number-row symbols to their physical US-QWERTY key
/// equivalent so letter/digit shortcuts work across keyboard layouts (Swift 4.8 `1400c7b`).
pub fn map_non_latin_key_to_us(ch: char) -> Option<char> {
    let lower = ch.to_lowercase().next()?;
    let mapped = match lower {
        // Russian (ЙЦУКЕН) -> US QWERTY physical positions
        'й' => 'q',
        'ц' => 'w',
        'у' => 'e',
        'к' => 'r',
        'е' => 't',
        'н' => 'y',
        'г' => 'u',
        'ш' => 'i',
        'щ' => 'o',
        'з' => 'p',
        'х' => '[',
        'ъ' => ']',
        'ф' => 'a',
        'ы' => 's',
        'в' => 'd',
        'а' => 'f',
        'п' => 'g',
        'р' => 'h',
        'о' => 'j',
        'л' => 'k',
        'д' => 'l',
        'ж' => ';',
        'э' => '\'',
        'я' => 'z',
        'ч' => 'x',
        'с' => 'c',
        'м' => 'v',
        'и' => 'b',
        'т' => 'n',
        'ь' => 'm',
        'б' => ',',
        'ю' => '.',
        // Greek -> US QWERTY physical positions
        'ς' => 'w',
        'ε' => 'e',
        'ρ' => 'r',
        'τ' => 't',
        'υ' => 'y',
        'θ' => 'u',
        'ι' => 'i',
        'ο' => 'o',
        'π' => 'p',
        'α' => 'a',
        'σ' => 's',
        'δ' => 'd',
        'φ' => 'f',
        'γ' => 'g',
        'η' => 'h',
        'ξ' => 'j',
        'κ' => 'k',
        'λ' => 'l',
        'ζ' => 'z',
        'χ' => 'x',
        'ψ' => 'c',
        'ω' => 'v',
        'β' => 'b',
        'ν' => 'n',
        'μ' => 'm',
        // Arabic -> US QWERTY physical positions
        'ض' => 'q',
        'ص' => 'w',
        'ث' => 'e',
        'ق' => 'r',
        'ف' => 't',
        'غ' => 'y',
        'ع' => 'u',
        'ه' => 'i',
        'خ' => 'o',
        'ح' => 'p',
        'ش' => 'a',
        'س' => 's',
        'ي' => 'd',
        'ب' => 'f',
        'ل' => 'g',
        'ا' => 'h',
        'ت' => 'j',
        'ن' => 'k',
        'م' => 'l',
        'ئ' => 'z',
        'ء' => 'x',
        'ؤ' => 'c',
        'ر' => 'v',
        'ى' => 'n',
        'ة' => 'm',
        // French AZERTY unshifted top number-row characters
        '&' => '1',
        'é' => '2',
        '"' => '3',
        '(' => '5',
        'è' => '7',
        'ç' => '9',
        'à' => '0',
        _ => return None,
    };
    Some(mapped)
}

pub fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == " " || raw == " " {
        return "space".to_string();
    }
    let lower = trimmed.to_lowercase();
    match lower.as_str() {
        "return" => "enter".to_string(),
        "esc" => "escape".to_string(),
        s => {
            let mut chars = s.chars();
            if let (Some(ch), None) = (chars.next(), chars.next())
                && let Some(us) = map_non_latin_key_to_us(ch)
            {
                return us.to_string();
            }
            s.to_string()
        }
    }
}

fn pretty_key_name(key: &str) -> String {
    match key {
        "space" => "Space".to_string(),
        "enter" => "Enter".to_string(),
        "escape" => "Esc".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Del".to_string(),
        "tab" => "Tab".to_string(),
        "pageup" => "PgUp".to_string(),
        "pagedown" => "PgDn".to_string(),
        s if s.len() == 1 => s.to_ascii_uppercase(),
        s if s.starts_with('f') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
            s.to_ascii_uppercase()
        }
        other => other.to_string(),
    }
}

/// Replaces `{CommandName}` placeholders (e.g. `{OpenFiles}`) with the current binding's
/// display label, so help text follows the user's shortcut settings. Unknown placeholders
/// are left untouched.
pub fn expand_shortcut_placeholders(text: &str, map: &ShortcutMap) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = &after[..close];
        match ShortcutCommand::ALL
            .iter()
            .find(|cmd| format!("{cmd:?}") == name)
        {
            Some(&cmd) => out.push_str(&map.binding_for(cmd).display_label()),
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Persisted custom shortcut overrides; supports up to 2 bindings (Primary + Secondary) per command.
/// Any omitted command falls back to its built-in defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ShortcutMap {
    #[serde(default)]
    pub overrides: BTreeMap<ShortcutCommand, KeyBinding>,
    /// Custom secondary binding overrides (TOML-safe: stores only concrete `KeyBinding` values).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secondary_overrides: BTreeMap<ShortcutCommand, KeyBinding>,
    /// Commands whose built-in default secondary binding was explicitly cleared.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub cleared_secondary: BTreeSet<ShortcutCommand>,
}

impl<'de> Deserialize<'de> for ShortcutMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawShortcutMap {
            #[serde(default)]
            overrides: BTreeMap<ShortcutCommand, KeyBinding>,
            #[serde(default)]
            secondary_overrides: BTreeMap<ShortcutCommand, Option<KeyBinding>>,
            #[serde(default)]
            cleared_secondary: BTreeSet<ShortcutCommand>,
        }
        let raw = RawShortcutMap::deserialize(deserializer)?;
        let mut secondary_overrides = BTreeMap::new();
        let mut cleared_secondary = raw.cleared_secondary;
        for (cmd, opt) in raw.secondary_overrides {
            match opt {
                Some(b) => {
                    cleared_secondary.remove(&cmd);
                    secondary_overrides.insert(cmd, b);
                }
                None => {
                    cleared_secondary.insert(cmd);
                }
            }
        }
        Ok(Self {
            overrides: raw.overrides,
            secondary_overrides,
            cleared_secondary,
        })
    }
}

/// Named user-saved shortcut layout preset (mirrors Swift `ShortcutPreset`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutPreset {
    pub name: String,
    pub map: ShortcutMap,
}

/// Portable `.amckeys` export envelope (mirrors Swift `.amckeys` shortcut preset export).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutExportFile {
    pub version: u32,
    pub name: String,
    pub bindings: BTreeMap<ShortcutCommand, KeyBinding>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secondary_bindings: BTreeMap<ShortcutCommand, KeyBinding>,
}

impl ShortcutMap {
    pub fn binding_for(&self, cmd: ShortcutCommand) -> KeyBinding {
        self.overrides
            .get(&cmd)
            .cloned()
            .unwrap_or_else(|| cmd.default_binding())
    }

    pub fn secondary_binding_for(&self, cmd: ShortcutCommand) -> Option<KeyBinding> {
        if let Some(b) = self.secondary_overrides.get(&cmd) {
            Some(b.clone())
        } else if self.cleared_secondary.contains(&cmd) {
            None
        } else {
            cmd.default_secondary_binding()
        }
    }

    pub fn bindings_for(&self, cmd: ShortcutCommand) -> Vec<KeyBinding> {
        let mut out = vec![self.binding_for(cmd)];
        if let Some(sec) = self.secondary_binding_for(cmd)
            && sec != out[0]
        {
            out.push(sec);
        }
        out
    }

    pub fn is_customized(&self, cmd: ShortcutCommand) -> bool {
        let primary_custom = self
            .overrides
            .get(&cmd)
            .is_some_and(|b| *b != cmd.default_binding());
        let secondary_custom = self.secondary_binding_for(cmd) != cmd.default_secondary_binding();
        primary_custom || secondary_custom
    }

    /// Finds another command in the same scope that currently uses `binding` (in either Primary or Secondary slot).
    pub fn find_conflict(
        &self,
        cmd: ShortcutCommand,
        binding: &KeyBinding,
    ) -> Option<ShortcutCommand> {
        let scope = cmd.scope();
        ShortcutCommand::ALL.iter().copied().find(|&other| {
            other != cmd
                && other.scope() == scope
                && (self.binding_for(other) == *binding
                    || self.secondary_binding_for(other).as_ref() == Some(binding))
        })
    }

    /// Assigns primary `binding` to `cmd`. If `binding` equals the default, removes the override entry.
    pub fn set_binding(&mut self, cmd: ShortcutCommand, binding: KeyBinding) {
        if binding == cmd.default_binding() {
            self.overrides.remove(&cmd);
        } else {
            self.overrides.insert(cmd, binding);
        }
    }

    /// Assigns or clears the secondary binding for `cmd`.
    pub fn set_secondary_binding(&mut self, cmd: ShortcutCommand, binding: Option<KeyBinding>) {
        if binding == cmd.default_secondary_binding() {
            self.secondary_overrides.remove(&cmd);
            self.cleared_secondary.remove(&cmd);
        } else {
            match binding {
                Some(b) => {
                    self.cleared_secondary.remove(&cmd);
                    self.secondary_overrides.insert(cmd, b);
                }
                None => {
                    self.secondary_overrides.remove(&cmd);
                    self.cleared_secondary.insert(cmd);
                }
            }
        }
    }

    /// Assigns `binding` to the specified slot (`Primary` or `Secondary`) of `cmd`.
    pub fn set_binding_slot(
        &mut self,
        cmd: ShortcutCommand,
        slot: ShortcutSlot,
        binding: KeyBinding,
    ) {
        match slot {
            ShortcutSlot::Primary => self.set_binding(cmd, binding),
            ShortcutSlot::Secondary => self.set_secondary_binding(cmd, Some(binding)),
        }
    }

    pub fn reset_command(&mut self, cmd: ShortcutCommand) {
        self.overrides.remove(&cmd);
        self.secondary_overrides.remove(&cmd);
        self.cleared_secondary.remove(&cmd);
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
        self.secondary_overrides.clear();
        self.cleared_secondary.clear();
    }

    /// Resolves which command in `scope` matches a keystroke event (checking both Primary and Secondary slots).
    /// Saved custom bindings win over built-in defaults, so a default that a later version adds
    /// or changes never shadows a key the user assigned themselves.
    pub fn resolve(
        &self,
        scope: ShortcutScope,
        key: &str,
        primary: bool,
        alt: bool,
        shift: bool,
    ) -> Option<ShortcutCommand> {
        let custom = ShortcutCommand::ALL.iter().copied().find(|&cmd| {
            cmd.scope() == scope
                && (self
                    .overrides
                    .get(&cmd)
                    .is_some_and(|b| b.matches(key, primary, alt, shift))
                    || self
                        .secondary_overrides
                        .get(&cmd)
                        .is_some_and(|b| b.matches(key, primary, alt, shift)))
        });
        if custom.is_some() {
            return custom;
        }
        ShortcutCommand::ALL.iter().copied().find(|&cmd| {
            cmd.scope() == scope
                && (self.binding_for(cmd).matches(key, primary, alt, shift)
                    || self
                        .secondary_binding_for(cmd)
                        .is_some_and(|b| b.matches(key, primary, alt, shift)))
        })
    }

    /// Lists every `(command, slot, is_customized)` bound to the given keystroke across `scopes`.
    pub fn commands_for_key(
        &self,
        scopes: &[ShortcutScope],
        key: &str,
        primary: bool,
        alt: bool,
        shift: bool,
    ) -> Vec<(ShortcutCommand, ShortcutSlot, bool)> {
        let mut out = Vec::new();
        for &cmd in ShortcutCommand::ALL {
            if !scopes.contains(&cmd.scope()) {
                continue;
            }
            if self.binding_for(cmd).matches(key, primary, alt, shift) {
                out.push((cmd, ShortcutSlot::Primary, self.is_customized(cmd)));
            } else if self
                .secondary_binding_for(cmd)
                .is_some_and(|b| b.matches(key, primary, alt, shift))
            {
                out.push((cmd, ShortcutSlot::Secondary, self.is_customized(cmd)));
            }
        }
        out
    }

    /// Exports all effective primary & secondary bindings as `.amckeys` JSON.
    pub fn export_amckeys_json(&self, name: impl Into<String>) -> Result<String, serde_json::Error> {
        let mut bindings = BTreeMap::new();
        let mut secondary_bindings = BTreeMap::new();
        for &cmd in ShortcutCommand::ALL {
            bindings.insert(cmd, self.binding_for(cmd));
            if let Some(sec) = self.secondary_binding_for(cmd) {
                secondary_bindings.insert(cmd, sec);
            }
        }
        let doc = ShortcutExportFile {
            version: 2,
            name: name.into(),
            bindings,
            secondary_bindings,
        };
        serde_json::to_string_pretty(&doc)
    }

    /// Imports bindings from a `.amckeys` JSON document (v1 or v2), storing only non-default overrides.
    /// Unknown command IDs from newer/older versions are skipped gracefully instead of failing
    /// the entire import, and imported keys are normalized.
    pub fn import_amckeys_json(raw: &str) -> Result<(String, Self), serde_json::Error> {
        #[derive(Deserialize)]
        struct RawShortcutExportFile {
            #[allow(dead_code)]
            #[serde(default)]
            version: u32,
            #[serde(default)]
            name: String,
            #[serde(default)]
            bindings: BTreeMap<String, KeyBinding>,
            #[serde(default)]
            secondary_bindings: BTreeMap<String, KeyBinding>,
        }
        let doc: RawShortcutExportFile = serde_json::from_str(raw)?;
        let mut map = Self::default();
        for (cmd_key, mut binding) in doc.bindings {
            if let Ok(cmd) =
                serde_json::from_value::<ShortcutCommand>(serde_json::Value::String(cmd_key))
            {
                binding.key = normalize_key(&binding.key);
                map.set_binding(cmd, binding);
            }
        }
        if doc.version >= 2 {
            for &cmd in ShortcutCommand::ALL {
                let key_name = serde_json::to_value(cmd)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string));
                if let Some(k) = key_name {
                    if let Some(mut sec) = doc.secondary_bindings.get(&k).cloned() {
                        sec.key = normalize_key(&sec.key);
                        map.set_secondary_binding(cmd, Some(sec));
                    } else if cmd.default_secondary_binding().is_some() {
                        map.set_secondary_binding(cmd, None);
                    }
                }
            }
        }
        Ok((doc.name, map))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_and_custom_shortcuts_per_scope() {
        let mut map = ShortcutMap::default();
        assert_eq!(
            map.resolve(ShortcutScope::Global, "o", true, false, false),
            Some(ShortcutCommand::OpenFiles)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "o", false, false, false),
            Some(ShortcutCommand::PreviewSetOut)
        );
        // Option+J / Option+X SwiftUI defaults + Shift+J / Shift+X secondary defaults
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "j", false, true, false),
            Some(ShortcutCommand::PreviewSlowReverse)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "j", false, false, true),
            Some(ShortcutCommand::PreviewSlowReverse)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "x", false, true, false),
            Some(ShortcutCommand::PreviewClearTrim)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "x", false, false, true),
            Some(ShortcutCommand::PreviewClearTrim)
        );

        // Rebind OpenFiles to Ctrl+Shift+Y and verify conflict detection
        let custom = KeyBinding::new("y", true, false, true);
        assert_eq!(map.find_conflict(ShortcutCommand::OpenFiles, &custom), None);
        map.set_binding(ShortcutCommand::OpenFiles, custom.clone());
        assert!(map.is_customized(ShortcutCommand::OpenFiles));
        assert_eq!(
            map.resolve(ShortcutScope::Global, "y", true, false, true),
            Some(ShortcutCommand::OpenFiles)
        );
        assert_eq!(
            map.find_conflict(ShortcutCommand::ToggleInspector, &custom),
            Some(ShortcutCommand::OpenFiles)
        );
    }

    #[test]
    fn supports_dual_bindings_and_key_inspection_across_scopes() {
        let mut map = ShortcutMap::default();
        let alt_snap = KeyBinding::new("f12", false, false, false);
        map.set_secondary_binding(ShortcutCommand::PreviewScreenshot, Some(alt_snap.clone()));
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "f12", false, false, false),
            Some(ShortcutCommand::PreviewScreenshot)
        );
        assert_eq!(
            map.find_conflict(ShortcutCommand::PreviewPlayPause, &alt_snap),
            Some(ShortcutCommand::PreviewScreenshot)
        );

        // Space is bound in both Preview and Fullscreen scopes
        let hits = map.commands_for_key(ShortcutScope::ALL, "space", false, false, false);
        assert!(hits.iter().any(|(c, _, _)| *c == ShortcutCommand::PreviewPlayPause));
        assert!(hits.iter().any(|(c, _, _)| *c == ShortcutCommand::FullscreenPlayPause));
    }

    #[test]
    fn round_trips_amckeys_json_export_import() {
        let mut map = ShortcutMap::default();
        map.set_binding(ShortcutCommand::PreviewScreenshot, KeyBinding::primary("s"));
        map.set_secondary_binding(
            ShortcutCommand::OpenFiles,
            Some(KeyBinding::new("o", true, false, true)),
        );
        let json = map.export_amckeys_json("Broadcast Studio").unwrap();
        let (name, restored) = ShortcutMap::import_amckeys_json(&json).unwrap();
        assert_eq!(name, "Broadcast Studio");
        assert_eq!(restored, map);
        assert_eq!(
            restored.binding_for(ShortcutCommand::PreviewScreenshot),
            KeyBinding::primary("s")
        );
        assert_eq!(
            restored.secondary_binding_for(ShortcutCommand::OpenFiles),
            Some(KeyBinding::new("o", true, false, true))
        );
    }

    #[test]
    fn matches_shortcuts_on_non_latin_and_azerty_keyboard_layouts() {
        let map = ShortcutMap::default();
        assert_eq!(
            map.resolve(ShortcutScope::Global, "щ", true, false, false),
            Some(ShortcutCommand::OpenFiles)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Global, "з", true, false, false),
            Some(ShortcutCommand::TogglePresetQuickSelect)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "ш", false, false, false),
            Some(ShortcutCommand::PreviewSetIn)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Preview, "ы", false, false, false),
            Some(ShortcutCommand::PreviewScreenshot)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Global, "π", true, false, false),
            Some(ShortcutCommand::TogglePresetQuickSelect)
        );
        assert_eq!(normalize_key("&"), "1");
    }

    #[test]
    fn swiftui_download_and_camera_card_defaults_have_no_conflicts() {
        let map = ShortcutMap::default();
        // SwiftUI parity: Cmd/Ctrl+D opens Download URL overlay ("D for download")
        assert_eq!(
            map.resolve(ShortcutScope::Global, "d", true, false, false),
            Some(ShortcutCommand::OpenQuickUrlOverlay)
        );
        // Alt/Option+D toggles Date Tag without colliding with Download
        assert_eq!(
            map.resolve(ShortcutScope::Global, "d", false, true, false),
            Some(ShortcutCommand::ToggleDateTag)
        );
        // SwiftUI parity: Cmd/Ctrl+Shift+I opens Memory Card Import
        assert_eq!(
            map.resolve(ShortcutScope::Global, "i", true, false, true),
            Some(ShortcutCommand::ImportCameraCard)
        );

        // Verify no two default bindings in the same scope collide
        for &cmd in ShortcutCommand::ALL {
            let primary = map.binding_for(cmd);
            assert_eq!(
                map.find_conflict(cmd, &primary),
                None,
                "default primary binding for {cmd:?} ({primary:?}) conflicts"
            );
            if let Some(sec) = map.secondary_binding_for(cmd) {
                assert_eq!(
                    map.find_conflict(cmd, &sec),
                    None,
                    "default secondary binding for {cmd:?} ({sec:?}) conflicts"
                );
            }
        }
    }

    #[test]
    fn swiftui_main_window_commands_have_parity_defaults() {
        let map = ShortcutMap::default();
        let global = |key: &str, primary: bool, alt: bool, shift: bool| {
            map.resolve(ShortcutScope::Global, key, primary, alt, shift)
        };
        // Swift ⌘R / ⌘⇧R reset the selection / the whole queue.
        assert_eq!(global("r", true, false, false), Some(ShortcutCommand::ResetSelected));
        assert_eq!(global("r", true, false, true), Some(ShortcutCommand::ResetAll));
        // Swift ⌃R (random tip) collapses onto Ctrl+R on Linux, so it moves to Alt+R.
        assert_eq!(global("r", false, true, false), Some(ShortcutCommand::NextTip));
        assert_eq!(global("a", true, false, true), Some(ShortcutCommand::DeselectAll));
        assert_eq!(global("backspace", false, false, false), Some(ShortcutCommand::RemoveSelected));
        assert_eq!(global("backspace", true, false, false), Some(ShortcutCommand::RemoveSelected));
        assert_eq!(global("u", true, false, false), Some(ShortcutCommand::ToggleUpload));
        assert_eq!(global("u", true, true, false), Some(ShortcutCommand::ToggleSourceUpload));
        assert_eq!(global("t", true, true, false), Some(ShortcutCommand::ToggleTranscription));
        assert_eq!(global("e", true, false, false), Some(ShortcutCommand::ToggleAutoEncode));
        assert_eq!(global("c", true, false, true), Some(ShortcutCommand::OpenCapture));
        assert_eq!(global("k", true, false, false), Some(ShortcutCommand::ShowShortcuts));
        assert_eq!(global("w", false, true, false), Some(ShortcutCommand::ToggleWatchFolder));
        // Existing defaults stay where they were.
        assert_eq!(global("m", true, false, false), Some(ShortcutCommand::ToggleMuteSelected));
        assert_eq!(global("w", true, false, false), Some(ShortcutCommand::ToggleWatchDrawer));
        assert_eq!(global("i", true, false, false), Some(ShortcutCommand::ToggleInspector));
        assert_eq!(global("d", false, true, false), Some(ShortcutCommand::ToggleDateTag));
    }

    #[test]
    fn saved_custom_bindings_win_over_new_or_changed_defaults() {
        // A user who bound a command to a key that later became another command's default
        // (here Alt+R, the new Next Tip default, and Ctrl+E, the new Auto-Encode default)
        // keeps their own binding.
        let mut map = ShortcutMap::default();
        map.set_binding(ShortcutCommand::ToggleMerge, KeyBinding::alt("r"));
        map.set_secondary_binding(ShortcutCommand::OpenFiles, Some(KeyBinding::primary("e")));
        assert_eq!(
            map.resolve(ShortcutScope::Global, "r", false, true, false),
            Some(ShortcutCommand::ToggleMerge)
        );
        assert_eq!(
            map.resolve(ShortcutScope::Global, "e", true, false, false),
            Some(ShortcutCommand::OpenFiles)
        );
        // The settings list still reports the overlap so the user can resolve it.
        assert_eq!(
            map.find_conflict(ShortcutCommand::NextTip, &KeyBinding::alt("r")),
            Some(ShortcutCommand::ToggleMerge)
        );
        // A saved Next Tip override survives the default change.
        let mut map = ShortcutMap::default();
        map.set_binding(ShortcutCommand::NextTip, KeyBinding::primary("r"));
        assert_eq!(
            map.resolve(ShortcutScope::Global, "r", true, false, false),
            Some(ShortcutCommand::NextTip)
        );
    }

    #[test]
    fn expands_shortcut_placeholders_from_current_bindings() {
        let mut map = ShortcutMap::default();
        let primary = KeyBinding::primary("o").display_label();
        assert_eq!(
            expand_shortcut_placeholders("Press {OpenFiles} to add files.", &map),
            format!("Press {primary} to add files.")
        );
        map.set_binding(ShortcutCommand::NextTip, KeyBinding::plain("f9"));
        assert_eq!(
            expand_shortcut_placeholders("{NextTip} for another tip", &map),
            "F9 for another tip"
        );
        // Unknown names and stray braces pass through unchanged.
        assert_eq!(
            expand_shortcut_placeholders("{Nope} and { open", &map),
            "{Nope} and { open"
        );
    }
}
