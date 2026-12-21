//! Quiet-inspired surface, color, hairline-ring, and elevation shadow system for `amc-ui`.
//!
//! Draws on Quiet.md's visual grammar — Nova's true-neutral carbon surface ramp,
//! Vega's crisp geometry, and AffectUI's `0.5px` hairline rings paired with
//! multi-layer feathered drop shadows — while preserving AMC's existing layout.

use gpui_kit::*;

/// Crisp AffectUI hairline stroke width (`0.5px`).
pub const HAIRLINE: Pixels = px(0.5);

/// Primary active selection border width (`2.0px`, visually distinct from hairline secondary selection).
pub const SELECTED_PRIMARY_BORDER: Pixels = px(2.0);

/// `const`-friendly opaque RGB color constructor (`0xRRGGBB`).
#[inline]
pub const fn c_rgb(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

/// `const`-friendly RGBA color constructor (`0xRRGGBBAA`).
#[inline]
pub const fn c_rgba(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xff) as f32 / 255.0,
        g: ((hex >> 16) & 0xff) as f32 / 255.0,
        b: ((hex >> 8) & 0xff) as f32 / 255.0,
        a: (hex & 0xff) as f32 / 255.0,
    }
}

/// Standard corner radii for consistent visual geometry.
pub mod radius {
    use gpui_kit::{Pixels, px};

    pub const XS: Pixels = px(4.0);
    pub const SM: Pixels = px(6.0);
    pub const MD: Pixels = px(8.0);
    pub const LG: Pixels = px(10.0);
    pub const XL: Pixels = px(12.0);
    pub const PILL: Pixels = px(999.0);
}

/// True-neutral carbon surface ladder (no muddy blue-slate cast).
///
/// Ordered from deepest recessed well to highest floating overlay so every
/// container separates cleanly by tone rather than thick borders.
pub mod surface {
    use super::{c_rgb, c_rgba};
    use gpui_kit::Rgba;

    /// Deepest stage for fullscreen video playback.
    pub const PLAYER_STAGE: Rgba = c_rgb(0x09090b);
    /// Fullscreen HUD top/bottom chrome bars.
    pub const PLAYER_BAR: Rgba = c_rgb(0x131316);
    /// Deep recessed wells: preview frames, thumbnails, command blocks, audio meters.
    pub const WELL: Rgba = c_rgb(0x0c0c0e);
    /// Root window canvas behind workspace content and cards (warm macOS/Quiet carbon).
    pub const CANVAS: Rgba = c_rgb(0x161618);
    /// Side panels (Inspector, Settings nav rail) — quiet plane with directional edge shadow.
    pub const PANEL: Rgba = c_rgb(0x19191c);
    /// Nested containers inside cards (filter bar, expanded child rows, recessed option strips).
    pub const SUBSURFACE: Rgba = c_rgb(0x1a1a1e);
    /// Window & page toolbars, section headers, bottom status footer.
    pub const CHROME: Rgba = c_rgb(0x1c1c1f);
    /// Toolbar glass pill capsule fill.
    pub const CAPSULE: Rgba = c_rgb(0x252529);
    /// Toolbar pill hover highlight.
    pub const CAPSULE_HOVER: Rgba = c_rgb(0x2e2e34);
    /// Collapsible drawers (Preset Selector, Watch Folder) floating slightly above chrome.
    pub const DRAWER: Rgba = c_rgb(0x1d1d21);
    /// Primary content cards (queue items, settings sections, workflow panels).
    pub const CARD: Rgba = c_rgb(0x202024);
    /// Subtle hover lift on interactive rows and cards.
    pub const CARD_HOVER: Rgba = c_rgb(0x26262b);
    /// Selected card surface — calm elevated neutral paired with an accent hairline ring.
    pub const CARD_SELECTED: Rgba = c_rgb(0x28282f);
    /// Drag-over highlight surface for reordering queue cards.
    pub const CARD_DRAG_OVER: Rgba = c_rgb(0x242a36);
    /// Encoding group card surface (faint cool tint so groups read as containers at a glance).
    pub const GROUP_CARD: Rgba = c_rgb(0x202229);
    /// Selected encoding group card surface.
    pub const GROUP_CARD_SELECTED: Rgba = c_rgb(0x262a36);
    /// Drag-over highlight surface when dragging clips into a group.
    pub const GROUP_DRAG_OVER: Rgba = c_rgb(0x222b3d);
    /// Floating popovers, modals, command overlays, and drag ghosts.
    pub const POPOVER: Rgba = c_rgb(0x232328);
    /// Compact status pill neutral fill (e.g. missing tool badge).
    pub const PILL_NEUTRAL: Rgba = c_rgb(0x2a2a30);
    /// Soft backdrop veil behind centered modals and overlays.
    pub const SCRIM: Rgba = c_rgba(0x00000099);
    /// Translucent dark badge fill over video/thumbnails.
    pub const MEDIA_OVERLAY: Rgba = c_rgba(0x0c0c0ecc);
}

/// Hairline ring and divider tokens (`0.5px` strokes).
pub mod ring {
    use super::{c_rgb, c_rgba};
    use gpui_kit::Rgba;

    /// Whisper-quiet inner dividers, table row lines, and recessed well edges.
    pub const SUBTLE: Rgba = c_rgba(0xffffff0e);
    /// Default hairline ring for cards, panels, toolbars, and drawers.
    pub const DEFAULT: Rgba = c_rgba(0xffffff17);
    /// Elevated hairline ring for popovers, modals, drag ghosts, and hovered surfaces.
    pub const STRONG: Rgba = c_rgba(0xffffff26);
    /// Faint accent ring for group containers and secondary active frames.
    pub const ACCENT_SUBTLE: Rgba = c_rgba(0x60a5fa4d);
    /// Crisp accent ring for selected cards and focused controls.
    pub const SELECTED: Rgba = c_rgba(0x60a5fab8);
    /// Brighter accent ring for the primary (focused) selected card in the queue.
    pub const SELECTED_PRIMARY: Rgba = c_rgba(0x60a5faf2);
    /// High-visibility ring for active drag targets and keyboard focus.
    pub const DRAG_OVER: Rgba = c_rgb(0x38bdf8);
    /// Recording / active danger ring.
    pub const DANGER: Rgba = c_rgba(0xf8717188);
    /// Dashed empty-state dropzone ring.
    pub const DROPZONE: Rgba = c_rgba(0xffffff1f);
}

/// Multi-layer feathered elevation shadow ladder.
///
/// Mirrors Quiet.md's elevation tiers (`plane`, `card`, `drawer`, `popover`, `modal`)
/// so surfaces float and separate cleanly without heavy borders.
pub mod shadow {
    use super::c_rgba;
    use gpui_kit::{BoxShadow, Hsla, point, px};

    #[inline]
    fn drop(x: f32, y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
        BoxShadow {
            color: Hsla::from(c_rgba(color)),
            offset: point(px(x), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        }
    }

    #[inline]
    fn inset(x: f32, y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
        BoxShadow {
            color: Hsla::from(c_rgba(color)),
            offset: point(px(x), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: true,
        }
    }

    /// Whisper-soft lift + faint top inner sheen for queue cards, group cards, and section cards.
    pub fn card() -> Vec<BoxShadow> {
        vec![
            inset(0.0, 0.5, 0.0, 0.0, 0xffffff0c),
            drop(0.0, 1.0, 2.0, 0.0, 0x00000038),
            drop(0.0, 4.0, 10.0, -2.0, 0x00000028),
        ]
    }

    /// Heightened lift for selected queue/group cards.
    pub fn card_selected() -> Vec<BoxShadow> {
        vec![
            inset(0.0, 0.5, 0.0, 0.0, 0xffffff14),
            drop(0.0, 1.0, 3.0, 0.0, 0x0000004d),
            drop(0.0, 6.0, 16.0, -3.0, 0x00000042),
        ]
    }

    /// Subtle inner recess for media frames, code/command blocks, and thumbnail wells.
    pub fn well_inset() -> Vec<BoxShadow> {
        vec![inset(0.0, 1.0, 4.0, 0.0, 0x00000050)]
    }

    /// Directional edge shadow cast leftward from the Inspector panel onto the queue canvas
    /// (Quiet.md `shadow::plane` convention).
    pub fn plane_left() -> Vec<BoxShadow> {
        vec![
            drop(-1.0, 0.0, 3.0, 0.0, 0x00000030),
            drop(-6.0, 0.0, 18.0, -4.0, 0x00000048),
        ]
    }

    /// Directional edge shadow cast rightward from the Settings nav rail onto its content pane.
    pub fn plane_right() -> Vec<BoxShadow> {
        vec![
            drop(1.0, 0.0, 3.0, 0.0, 0x00000030),
            drop(6.0, 0.0, 18.0, -4.0, 0x00000048),
        ]
    }

    /// Subtle downward cast under top toolbars and page header bars.
    pub fn bar_bottom() -> Vec<BoxShadow> {
        vec![drop(0.0, 2.0, 8.0, -2.0, 0x00000038)]
    }

    /// Subtle upward cast above bottom status footers.
    pub fn bar_top() -> Vec<BoxShadow> {
        vec![drop(0.0, -2.0, 8.0, -2.0, 0x00000030)]
    }

    /// Soft downward elevation for collapsible Preset and Watch Folder drawers.
    pub fn drawer() -> Vec<BoxShadow> {
        vec![
            drop(0.0, 4.0, 12.0, -2.0, 0x0000004d),
            drop(0.0, 12.0, 28.0, -6.0, 0x0000003d),
        ]
    }

    /// AffectUI floating frame shadow (drag ghosts, floating HUD chips, compact popovers).
    pub fn popover() -> Vec<BoxShadow> {
        vec![
            inset(0.0, 0.5, 0.0, 0.0, 0xffffff14),
            drop(0.0, 2.0, 6.0, -1.0, 0x00000059),
            drop(0.0, 10.0, 24.0, -4.0, 0x00000066),
            drop(0.0, 18.0, 40.0, -8.0, 0x00000040),
        ]
    }

    /// Deep feathered elevation for centered modals (`About`, `Preset Quick-Select`).
    pub fn modal() -> Vec<BoxShadow> {
        vec![
            inset(0.0, 0.5, 0.0, 0.0, 0xffffff16),
            drop(0.0, 4.0, 12.0, -2.0, 0x00000066),
            drop(0.0, 18.0, 48.0, -8.0, 0x00000080),
        ]
    }
}

/// Low-glare tinted badge/chip colors `(bg, hairline_border, fg)`.
#[derive(Debug, Clone, Copy)]
pub struct TintStyle {
    pub bg: Rgba,
    pub border: Rgba,
    pub fg: Rgba,
}

/// Semantic conversion status colors.
pub mod status {
    use super::{TintStyle, c_rgb, c_rgba};
    use amc_core::ConversionStatus;
    use gpui_kit::Rgba;

    pub fn badge(status: ConversionStatus) -> TintStyle {
        match status {
            ConversionStatus::Downloading => TintStyle {
                bg: c_rgba(0xa855f724),
                border: c_rgba(0xc084fc66),
                fg: c_rgb(0xd8b4fe),
            },
            ConversionStatus::Waiting => TintStyle {
                bg: c_rgba(0xffffff0f),
                border: c_rgba(0xffffff1a),
                fg: c_rgb(0xc8c8d0),
            },
            ConversionStatus::Converting => TintStyle {
                bg: c_rgba(0x3b82f624),
                border: c_rgba(0x60a5fa44),
                fg: c_rgb(0x93c5fd),
            },
            ConversionStatus::Done => TintStyle {
                bg: c_rgba(0x22c55e22),
                border: c_rgba(0x4ade8040),
                fg: c_rgb(0x86efac),
            },
            ConversionStatus::Failed => TintStyle {
                bg: c_rgba(0xef444424),
                border: c_rgba(0xf8717148),
                fg: c_rgb(0xfca5a5),
            },
            ConversionStatus::Cancelled => TintStyle {
                bg: c_rgba(0xeab30822),
                border: c_rgba(0xfacc1544),
                fg: c_rgb(0xfde047),
            },
        }
    }

    pub fn dot(status: ConversionStatus) -> Rgba {
        match status {
            ConversionStatus::Downloading => c_rgb(0xc084fc),
            ConversionStatus::Waiting => c_rgb(0x71717a),
            ConversionStatus::Converting => c_rgb(0x60a5fa),
            ConversionStatus::Done => c_rgb(0x4ade80),
            ConversionStatus::Failed => c_rgb(0xf87171),
            ConversionStatus::Cancelled => c_rgb(0xfacc15),
        }
    }
}

/// Semantic notice / alert banner tints.
pub mod banner {
    use super::{TintStyle, c_rgb, c_rgba};

    pub const WARNING: TintStyle = TintStyle {
        bg: c_rgba(0xca8a041f),
        border: c_rgba(0xeab30840),
        fg: c_rgb(0xfde047),
    };

    pub const INFO: TintStyle = TintStyle {
        bg: c_rgba(0x3b82f61c),
        border: c_rgba(0x60a5fa3d),
        fg: c_rgb(0x93c5fd),
    };

    pub const SUCCESS: TintStyle = TintStyle {
        bg: c_rgba(0x16a34a1f),
        border: c_rgba(0x4ade803d),
        fg: c_rgb(0x86efac),
    };

    pub const DANGER: TintStyle = TintStyle {
        bg: c_rgba(0xdc262622),
        border: c_rgba(0xf8717144),
        fg: c_rgb(0xfca5a5),
    };
}

/// Calm, desaturated chip tints for queue/group metadata pills.
pub mod chip {
    use super::{TintStyle, c_rgb, c_rgba};

    pub const NEUTRAL: TintStyle = TintStyle {
        bg: c_rgba(0xffffff0f),
        border: c_rgba(0xffffff18),
        fg: c_rgb(0xd4d4d8),
    };
    pub const BLUE: TintStyle = TintStyle {
        bg: c_rgba(0x3b82f620),
        border: c_rgba(0x60a5fa3d),
        fg: c_rgb(0x93c5fd),
    };
    pub const SKY: TintStyle = TintStyle {
        bg: c_rgba(0x0ea5e920),
        border: c_rgba(0x38bdf83d),
        fg: c_rgb(0x7dd3fc),
    };
    pub const CYAN: TintStyle = TintStyle {
        bg: c_rgba(0x06b6d420),
        border: c_rgba(0x22d3ee3d),
        fg: c_rgb(0x67e8f9),
    };
    pub const AMBER: TintStyle = TintStyle {
        bg: c_rgba(0xf59e0b20),
        border: c_rgba(0xfbbf243d),
        fg: c_rgb(0xfcd34d),
    };
    pub const PURPLE: TintStyle = TintStyle {
        bg: c_rgba(0xa855f720),
        border: c_rgba(0xc084fc3d),
        fg: c_rgb(0xd8b4fe),
    };
    pub const EMERALD: TintStyle = TintStyle {
        bg: c_rgba(0x10b98120),
        border: c_rgba(0x34d3993d),
        fg: c_rgb(0x6ee7b7),
    };
    pub const PINK: TintStyle = TintStyle {
        bg: c_rgba(0xec489920),
        border: c_rgba(0xf472b63d),
        fg: c_rgb(0xf9a8d4),
    };
    pub const TEAL: TintStyle = TintStyle {
        bg: c_rgba(0x14b8a620),
        border: c_rgba(0x2dd4bf3d),
        fg: c_rgb(0x5eead4),
    };
    pub const INDIGO: TintStyle = TintStyle {
        bg: c_rgba(0x6366f120),
        border: c_rgba(0x818cf83d),
        fg: c_rgb(0xa5b4fc),
    };
    pub const GREEN: TintStyle = TintStyle {
        bg: c_rgba(0x16a34a20),
        border: c_rgba(0x4ade803d),
        fg: c_rgb(0x86efac),
    };
    pub const RED: TintStyle = TintStyle {
        bg: c_rgba(0xdc262622),
        border: c_rgba(0xf8717144),
        fg: c_rgb(0xfca5a5),
    };
}

/// Convenience helper: a `0.5px` full-width horizontal hairline divider.
pub fn divider_h() -> Div {
    div().h(HAIRLINE).w_full().bg(ring::SUBTLE)
}

struct QuietTooltip {
    text: SharedString,
}

impl Render for QuietTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded(radius::SM)
            .bg(surface::POPOVER)
            .border(HAIRLINE)
            .border_color(ring::STRONG)
            .shadow(shadow::popover())
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(c_rgb(0xededf0))
            .child(self.text.clone())
    }
}

/// Returns a GPUI tooltip builder closure styled with Quiet's floating popover surface.
pub fn tooltip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = label.into();
    move |_window, cx| {
        let text = text.clone();
        cx.new(move |_| QuietTooltip { text }).into()
    }
}

/// Apply Quiet's neutral dark surface/border/accent tokens to `gpui_kit`'s active `Theme`
/// so built-in `Button`, `Input`, and `Progress` widgets blend seamlessly.
pub fn apply_quiet_theme(cx: &mut App) {
    let theme = gpui_kit::component::theme::Theme::global_mut(cx);
    theme.colors.background = surface::CANVAS.into();
    theme.colors.primary = c_rgb(0x2563eb).into();
    theme.colors.primary_hover = c_rgb(0x3b82f6).into();
    theme.colors.primary_active = c_rgb(0x1d4ed8).into();
    theme.colors.primary_foreground = c_rgb(0xffffff).into();
    theme.colors.secondary = surface::CAPSULE.into();
    theme.colors.secondary_hover = surface::CAPSULE_HOVER.into();
    theme.colors.secondary_active = surface::CARD_SELECTED.into();
    theme.colors.muted = surface::SUBSURFACE.into();
    theme.colors.border = ring::DEFAULT.into();
    theme.colors.input = ring::DEFAULT.into();
    theme.colors.popover = surface::POPOVER.into();
    theme.colors.sidebar = surface::PANEL.into();
    theme.colors.sidebar_border = ring::DEFAULT.into();
    theme.colors.title_bar = surface::CHROME.into();
    theme.colors.title_bar_border = ring::DEFAULT.into();
    theme.colors.foreground = c_rgb(0xededf0).into();
    theme.colors.muted_foreground = c_rgb(0x94949e).into();
}
