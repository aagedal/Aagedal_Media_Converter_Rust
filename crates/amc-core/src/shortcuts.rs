use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

/// Bindable application commands across global, preview/trim, and fullscreen scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShortcutCommand {
    // Global commands
    OpenFiles,
    StartOrCancelConversion,
    TogglePresetQuickSelect,
    ToggleSettings,
    ToggleInspector,
    ToggleWatchDrawer,
    FocusSearch,
    ToggleDateTag,
    OpenQuickUrlOverlay,
    NextTip,
    // Preview & Trim commands
    PreviewPlayPause,
    PreviewStepBack,
    PreviewStepForward,
    PreviewSetIn,
    PreviewSetOut,
    PreviewClearTrim,
    PreviewPrevKeyframe,
    PreviewNextKeyframe,
    PreviewSnapTrimKeyframes,
    PreviewScreenshot,
    PreviewToggleFullscreen,
    PreviewToggleMute,
    // Fullscreen commands
    FullscreenPlayPause,
    FullscreenSetIn,
    FullscreenSetOut,
    FullscreenToggleMute,
    FullscreenVolumeUp,
    FullscreenVolumeDown,
    FullscreenScreenshot,
    FullscreenExit,
}

impl ShortcutCommand {
    pub const ALL: &'static [Self] = &[
        Self::OpenFiles,
        Self::StartOrCancelConversion,
        Self::TogglePresetQuickSelect,
        Self::ToggleSettings,
        Self::ToggleInspector,
        Self::ToggleWatchDrawer,
        Self::FocusSearch,
        Self::ToggleDateTag,
        Self::OpenQuickUrlOverlay,
        Self::NextTip,
        Self::PreviewPlayPause,
        Self::PreviewStepBack,
        Self::PreviewStepForward,
        Self::PreviewSetIn,
        Self::PreviewSetOut,
        Self::PreviewClearTrim,
        Self::PreviewPrevKeyframe,
        Self::PreviewNextKeyframe,
        Self::PreviewSnapTrimKeyframes,
        Self::PreviewScreenshot,
        Self::PreviewToggleFullscreen,
        Self::PreviewToggleMute,
        Self::FullscreenPlayPause,
        Self::FullscreenSetIn,
        Self::FullscreenSetOut,
        Self::FullscreenToggleMute,
        Self::FullscreenVolumeUp,
        Self::FullscreenVolumeDown,
        Self::FullscreenScreenshot,
        Self::FullscreenExit,
    ];

    pub fn scope(self) -> ShortcutScope {
        match self {
            Self::OpenFiles
            | Self::StartOrCancelConversion
            | Self::TogglePresetQuickSelect
            | Self::ToggleSettings
            | Self::ToggleInspector
            | Self::ToggleWatchDrawer
            | Self::FocusSearch
            | Self::ToggleDateTag
            | Self::OpenQuickUrlOverlay
            | Self::NextTip => ShortcutScope::Global,
            Self::PreviewPlayPause
            | Self::PreviewStepBack
            | Self::PreviewStepForward
            | Self::PreviewSetIn
            | Self::PreviewSetOut
            | Self::PreviewClearTrim
            | Self::PreviewPrevKeyframe
            | Self::PreviewNextKeyframe
            | Self::PreviewSnapTrimKeyframes
            | Self::PreviewScreenshot
            | Self::PreviewToggleFullscreen
            | Self::PreviewToggleMute => ShortcutScope::Preview,
            Self::FullscreenPlayPause
            | Self::FullscreenSetIn
            | Self::FullscreenSetOut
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
            Self::StartOrCancelConversion => "Start / Cancel Conversion",
            Self::TogglePresetQuickSelect => "Preset Quick-Select Overlay",
            Self::ToggleSettings => "Open / Close Settings",
            Self::ToggleInspector => "Toggle Clip Inspector",
            Self::ToggleWatchDrawer => "Toggle Watch Folder Drawer",
            Self::FocusSearch => "Search Metadata",
            Self::ToggleDateTag => "Toggle Date Tag on Selected Clip",
            Self::OpenQuickUrlOverlay => "Quick Download URL Overlay",
            Self::NextTip => "Show Next Workflow Tip",
            Self::PreviewPlayPause => "Play / Pause",
            Self::PreviewStepBack => "Step Frame Back",
            Self::PreviewStepForward => "Step Frame Forward",
            Self::PreviewSetIn => "Set Trim In Point",
            Self::PreviewSetOut => "Set Trim Out Point",
            Self::PreviewClearTrim => "Clear Trim In/Out",
            Self::PreviewPrevKeyframe => "Jump to Previous Keyframe",
            Self::PreviewNextKeyframe => "Jump to Next Keyframe",
            Self::PreviewSnapTrimKeyframes => "Snap Trim to Keyframes",
            Self::PreviewScreenshot => "Capture Still Screenshot",
            Self::PreviewToggleFullscreen => "Open Fullscreen Player",
            Self::PreviewToggleMute => "Toggle Mute",
            Self::FullscreenPlayPause => "Play / Pause",
            Self::FullscreenSetIn => "Set Trim In Point",
            Self::FullscreenSetOut => "Set Trim Out Point",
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
            Self::StartOrCancelConversion => KeyBinding::primary("enter"),
            Self::TogglePresetQuickSelect => KeyBinding::primary("p"),
            Self::ToggleSettings => KeyBinding::primary(","),
            Self::ToggleInspector => KeyBinding::primary("i"),
            Self::ToggleWatchDrawer => KeyBinding::primary("w"),
            Self::FocusSearch => KeyBinding::primary("f"),
            Self::ToggleDateTag => KeyBinding::primary("d"),
            Self::OpenQuickUrlOverlay => KeyBinding::primary("u"),
            Self::NextTip => KeyBinding::primary("r"),
            Self::PreviewPlayPause => KeyBinding::plain("space"),
            Self::PreviewStepBack => KeyBinding::plain("left"),
            Self::PreviewStepForward => KeyBinding::plain("right"),
            Self::PreviewSetIn => KeyBinding::plain("i"),
            Self::PreviewSetOut => KeyBinding::plain("o"),
            Self::PreviewClearTrim => KeyBinding::shift("x"),
            Self::PreviewPrevKeyframe => KeyBinding::plain("["),
            Self::PreviewNextKeyframe => KeyBinding::plain("]"),
            Self::PreviewSnapTrimKeyframes => KeyBinding::shift("k"),
            Self::PreviewScreenshot => KeyBinding::plain("s"),
            Self::PreviewToggleFullscreen => KeyBinding::plain("f"),
            Self::PreviewToggleMute => KeyBinding::plain("m"),
            Self::FullscreenPlayPause => KeyBinding::plain("space"),
            Self::FullscreenSetIn => KeyBinding::plain("i"),
            Self::FullscreenSetOut => KeyBinding::plain("o"),
            Self::FullscreenToggleMute => KeyBinding::plain("m"),
            Self::FullscreenVolumeUp => KeyBinding::plain("up"),
            Self::FullscreenVolumeDown => KeyBinding::plain("down"),
            Self::FullscreenScreenshot => KeyBinding::plain("s"),
            Self::FullscreenExit => KeyBinding::plain("escape"),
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
        s if s.len() == 1 => s.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

/// Persisted custom shortcut overrides; any omitted command falls back to its built-in default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutMap {
    #[serde(default)]
    pub overrides: BTreeMap<ShortcutCommand, KeyBinding>,
}

/// Portable `.amckeys` export envelope (mirrors Swift `.amckeys` shortcut preset export).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutExportFile {
    pub version: u32,
    pub name: String,
    pub bindings: BTreeMap<ShortcutCommand, KeyBinding>,
}

impl ShortcutMap {
    pub fn binding_for(&self, cmd: ShortcutCommand) -> KeyBinding {
        self.overrides
            .get(&cmd)
            .cloned()
            .unwrap_or_else(|| cmd.default_binding())
    }

    pub fn is_customized(&self, cmd: ShortcutCommand) -> bool {
        self.overrides
            .get(&cmd)
            .is_some_and(|b| *b != cmd.default_binding())
    }

    /// Finds another command in the same scope that currently uses `binding`.
    pub fn find_conflict(
        &self,
        cmd: ShortcutCommand,
        binding: &KeyBinding,
    ) -> Option<ShortcutCommand> {
        let scope = cmd.scope();
        ShortcutCommand::ALL.iter().copied().find(|&other| {
            other != cmd && other.scope() == scope && self.binding_for(other) == *binding
        })
    }

    /// Assigns `binding` to `cmd`. If `binding` equals the default, removes the override entry.
    pub fn set_binding(&mut self, cmd: ShortcutCommand, binding: KeyBinding) {
        if binding == cmd.default_binding() {
            self.overrides.remove(&cmd);
        } else {
            self.overrides.insert(cmd, binding);
        }
    }

    pub fn reset_command(&mut self, cmd: ShortcutCommand) {
        self.overrides.remove(&cmd);
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// Resolves which command in `scope` matches a keystroke event.
    pub fn resolve(
        &self,
        scope: ShortcutScope,
        key: &str,
        primary: bool,
        alt: bool,
        shift: bool,
    ) -> Option<ShortcutCommand> {
        ShortcutCommand::ALL.iter().copied().find(|&cmd| {
            cmd.scope() == scope && self.binding_for(cmd).matches(key, primary, alt, shift)
        })
    }

    /// Exports all effective bindings as `.amckeys` JSON.
    pub fn export_amckeys_json(&self, name: impl Into<String>) -> Result<String, serde_json::Error> {
        let mut bindings = BTreeMap::new();
        for &cmd in ShortcutCommand::ALL {
            bindings.insert(cmd, self.binding_for(cmd));
        }
        let doc = ShortcutExportFile {
            version: 1,
            name: name.into(),
            bindings,
        };
        serde_json::to_string_pretty(&doc)
    }

    /// Imports bindings from a `.amckeys` JSON document, storing only non-default overrides.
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
        }
        let doc: RawShortcutExportFile = serde_json::from_str(raw)?;
        let mut map = Self::default();
        for (cmd_key, mut binding) in doc.bindings {
            if let Ok(cmd) = serde_json::from_value::<ShortcutCommand>(serde_json::Value::String(
                cmd_key,
            )) {
                binding.key = normalize_key(&binding.key);
                map.set_binding(cmd, binding);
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

        // Rebind OpenFiles to Ctrl+Shift+A and verify conflict detection
        let custom = KeyBinding::new("a", true, false, true);
        assert_eq!(map.find_conflict(ShortcutCommand::OpenFiles, &custom), None);
        map.set_binding(ShortcutCommand::OpenFiles, custom.clone());
        assert!(map.is_customized(ShortcutCommand::OpenFiles));
        assert_eq!(
            map.resolve(ShortcutScope::Global, "a", true, false, true),
            Some(ShortcutCommand::OpenFiles)
        );
        assert_eq!(
            map.find_conflict(ShortcutCommand::ToggleInspector, &custom),
            Some(ShortcutCommand::OpenFiles)
        );
    }

    #[test]
    fn round_trips_amckeys_json_export_import() {
        let mut map = ShortcutMap::default();
        map.set_binding(ShortcutCommand::PreviewScreenshot, KeyBinding::primary("s"));
        let json = map.export_amckeys_json("Broadcast Studio").unwrap();
        let (name, restored) = ShortcutMap::import_amckeys_json(&json).unwrap();
        assert_eq!(name, "Broadcast Studio");
        assert_eq!(restored, map);
        assert_eq!(
            restored.binding_for(ShortcutCommand::PreviewScreenshot),
            KeyBinding::primary("s")
        );
    }

    #[test]
    fn matches_shortcuts_on_non_latin_and_azerty_keyboard_layouts() {
        let map = ShortcutMap::default();
        // Russian ЙЦУКЕН: 'щ' is on the physical 'o' key, 'з' on 'p', 'ш' on 'i', 'ы' on 's'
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
        // Greek: 'π' is on physical 'p'
        assert_eq!(
            map.resolve(ShortcutScope::Global, "π", true, false, false),
            Some(ShortcutCommand::TogglePresetQuickSelect)
        );
        // French AZERTY top row '&' maps to '1'
        assert_eq!(normalize_key("&"), "1");
    }
}
