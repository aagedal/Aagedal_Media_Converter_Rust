//! Crisp vector SVG icon pack matching the SwiftUI Aagedal Media Converter iconography,
//! rendered natively on the GPU via GPUI's `svg()` element.

use gpui_kit::*;
use std::borrow::Cow;

/// All built-in AMC icons served under the `"amc/*.svg"` asset namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmcIcon {
    PlayCircle,
    PlaySolid,
    PlaySquareStack,
    StopCircle,
    FolderOutput,
    Eye,
    EyeFill,
    RecordCircle,
    PlusCircle,
    DownloadCircle,
    ResetCircle,
    Layers,
    LayersSlash,
    ChevronsUpDown,
    Settings,
    EncodingGroups,
    History,
    BarChartOutline,
    BarChartFill,
    FileNames,
    CameraOnRectangle,
    CaptionsBubble,
    Ocr,
    CloudSync,
    Updates,
    Keyboard,
    Globe,
    Stethoscope,
    FilmStack,
    VolumeOn,
    VolumeOff,
    Scissors,
    Info,
    Sliders,
    Subtitles,
    BarChart,
    CloudUpload,
    CalendarTag,
    Comment,
    RemoveCircle,
    Close,
    Waveform,
    PlusFilled,
    MinusFilled,
    Tag,
    Search,
    Folder,
    Trash,
    ExternalLink,
    MoreHorizontal,
    Check,
    Clock,
    Camera,
    Timeline,
    Sparkles,
    Copy,
    GripVertical,
    AlertTriangle,
}

impl AmcIcon {
    pub fn path(self) -> &'static str {
        match self {
            Self::PlayCircle => "amc/play-circle.svg",
            Self::PlaySolid => "amc/play-solid.svg",
            Self::PlaySquareStack => "amc/play-square-stack.svg",
            Self::StopCircle => "amc/stop-circle.svg",
            Self::FolderOutput => "amc/folder-output.svg",
            Self::Eye => "amc/eye.svg",
            Self::EyeFill => "amc/eye-fill.svg",
            Self::RecordCircle => "amc/record-circle.svg",
            Self::PlusCircle => "amc/plus-circle.svg",
            Self::DownloadCircle => "amc/download-circle.svg",
            Self::ResetCircle => "amc/reset-circle.svg",
            Self::Layers => "amc/layers.svg",
            Self::LayersSlash => "amc/layers-slash.svg",
            Self::ChevronsUpDown => "amc/chevrons-up-down.svg",
            Self::Settings => "amc/settings.svg",
            Self::EncodingGroups => "amc/encoding-groups.svg",
            Self::History => "amc/history.svg",
            Self::BarChartOutline => "amc/bar-chart-outline.svg",
            Self::BarChartFill => "amc/bar-chart-fill.svg",
            Self::FileNames => "amc/file-names.svg",
            Self::CameraOnRectangle => "amc/camera-on-rectangle.svg",
            Self::CaptionsBubble => "amc/captions-bubble.svg",
            Self::Ocr => "amc/ocr.svg",
            Self::CloudSync => "amc/cloud-sync.svg",
            Self::Updates => "amc/updates.svg",
            Self::Keyboard => "amc/keyboard.svg",
            Self::Globe => "amc/globe.svg",
            Self::Stethoscope => "amc/stethoscope.svg",
            Self::FilmStack => "amc/film-stack.svg",
            Self::VolumeOn => "amc/volume-on.svg",
            Self::VolumeOff => "amc/volume-off.svg",
            Self::Scissors => "amc/scissors.svg",
            Self::Info => "amc/info.svg",
            Self::Sliders => "amc/sliders.svg",
            Self::Subtitles => "amc/subtitles.svg",
            Self::BarChart => "amc/bar-chart.svg",
            Self::CloudUpload => "amc/cloud-upload.svg",
            Self::CalendarTag => "amc/calendar-tag.svg",
            Self::Comment => "amc/comment.svg",
            Self::RemoveCircle => "amc/remove-circle.svg",
            Self::Close => "amc/close.svg",
            Self::Waveform => "amc/waveform.svg",
            Self::PlusFilled => "amc/plus-filled.svg",
            Self::MinusFilled => "amc/minus-filled.svg",
            Self::Tag => "amc/tag.svg",
            Self::Search => "amc/search.svg",
            Self::Folder => "amc/folder.svg",
            Self::Trash => "amc/trash.svg",
            Self::ExternalLink => "amc/external-link.svg",
            Self::MoreHorizontal => "amc/more-horizontal.svg",
            Self::Check => "amc/check.svg",
            Self::Clock => "amc/clock.svg",
            Self::Camera => "amc/camera.svg",
            Self::Timeline => "amc/timeline.svg",
            Self::Sparkles => "amc/sparkles.svg",
            Self::Copy => "amc/copy.svg",
            Self::GripVertical => "amc/grip-vertical.svg",
            Self::AlertTriangle => "amc/alert-triangle.svg",
        }
    }

    pub fn svg_bytes(path: &str) -> Option<&'static [u8]> {
        match path {
            "amc/play-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.5"/><polygon points="10 8.5 16 12 10 15.5 10 8.5" fill="currentColor" stroke="none"/></svg>"##),
            "amc/play-solid.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M7.5 5.25a1 1 0 0 1 1.52-.85l10.2 6.75a1 1 0 0 1 0 1.7l-10.2 6.75a1 1 0 0 1-1.52-.85V5.25z"/></svg>"##),
            "amc/play-square-stack.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8.5 3.75h7"/><path d="M6.5 6.75h11"/><path d="M6.5 9.75h11a2.25 2.25 0 0 1 2.25 2.25v7a2.25 2.25 0 0 1-2.25 2.25h-11A2.25 2.25 0 0 1 4.25 19v-7a2.25 2.25 0 0 1 2.25-2.25zm3.3 2.85v5.8l5.1-2.9-5.1-2.9z" fill="currentColor" fill-rule="evenodd" stroke="none"/></svg>"##),
            "amc/stop-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.5"/><rect x="9" y="9" width="6" height="6" rx="1" fill="currentColor" stroke="none"/></svg>"##),
            "amc/folder-output.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5a2 2 0 0 1 2-2h4.2l2 2h6.8a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-9.5z"/><path d="M12 11v5"/><path d="m9.5 13.5 2.5-2.5 2.5 2.5"/></svg>"##),
            "amc/eye.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M2.2 12s3.5-6.5 9.8-6.5S21.8 12 21.8 12s-3.5 6.5-9.8 6.5S2.2 12 2.2 12z"/><circle cx="12" cy="12" r="2.8"/></svg>"##),
            "amc/eye-fill.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path fill-rule="evenodd" d="M12 5.5C6.2 5.5 2 12 2 12s4.2 6.5 10 6.5S22 12 22 12s-4.2-6.5-10-6.5zm0 2.5a4 4 0 1 0 0 8 4 4 0 0 0 0-8z"/><circle cx="12" cy="12" r="2.2"/></svg>"##),
            "amc/record-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.6" fill="currentColor" stroke="none"/></svg>"##),
            "amc/plus-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/></svg>"##),
            "amc/download-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 8v7.5"/><path d="m8.8 12.5 3.2 3.2 3.2-3.2"/></svg>"##),
            "amc/reset-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.2"/><path d="M8.5 10.2a4.3 4.3 0 1 0 .6-1.9"/><path d="M7.6 6.7v3.2h3.2"/></svg>"##),
            "amc/layers.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 8 12 13 3 8 12 3"/><polyline points="3 12.5 12 17.5 21 12.5"/><polyline points="3 16.5 12 21.5 21 16.5"/></svg>"##),
            "amc/layers-slash.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3.5 20.5 8 12 12.5 3.5 8 12 3.5"/><polyline points="3.5 12 12 16.5 20.5 12"/><polyline points="3.5 16 12 20.5 20.5 16"/><line x1="3.5" y1="3.5" x2="20.5" y2="20.5" stroke-width="2.1"/></svg>"##),
            "amc/chevrons-up-down.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7 9 5-5 5 5"/><path d="m7 15 5 5 5-5"/></svg>"##),
            "amc/settings.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="7.2"/><circle cx="12" cy="12" r="2.6"/><path d="M12 2.5v2.3M12 19.2v2.3M2.5 12h2.3M19.2 12h2.3M5.3 5.3l1.6 1.6M17.1 17.1l1.6 1.6M18.7 5.3l-1.6 1.6M6.9 17.1l-1.6 1.6"/><path d="M12 9.4V4.8M9.8 13.3l-4 2.3M14.2 13.3l4 2.3"/></svg>"##),
            "amc/encoding-groups.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M8 4h8"/><path d="M6 7h12"/><rect x="4" y="10" width="16" height="10" rx="2.2"/></svg>"##),
            "amc/history.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 12a8.5 8.5 0 1 0 2.5-6l-2.5 2"/><path d="M3.5 4v4h4"/><path d="M12 7.5v4.5l3 1.8"/></svg>"##),
            "amc/bar-chart-outline.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="12.5" width="4" height="7.5" rx="1"/><rect x="10" y="7.5" width="4" height="12.5" rx="1"/><rect x="16.5" y="4" width="4" height="16" rx="1"/></svg>"##),
            "amc/bar-chart-fill.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="3.5" y="12" width="4" height="8" rx="1"/><rect x="10" y="7" width="4" height="13" rx="1"/><rect x="16.5" y="4" width="4" height="16" rx="1"/></svg>"##),
            "amc/file-names.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 18 7.5 6.5 11.5 18"/><path d="M4.8 14.5h5.4"/><path d="M14.5 12.2c.6-.9 1.6-1.4 2.8-1.4 1.8 0 2.9 1 2.9 2.7V18"/><path d="M20.2 14.8h-2.9c-1.5 0-2.5.7-2.5 1.8 0 1 .9 1.6 2.1 1.6 1.4 0 2.6-.7 3.3-1.8"/></svg>"##),
            "amc/camera-on-rectangle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="4.5" width="13.5" height="10.5" rx="2"/><path d="M9.5 11.5h2.2l1-1.5h3.6l1 1.5h2.2a1.5 1.5 0 0 1 1.5 1.5v5a1.5 1.5 0 0 1-1.5 1.5h-10a1.5 1.5 0 0 1-1.5-1.5v-5a1.5 1.5 0 0 1 1.5-1.5z"/><circle cx="14.5" cy="15.5" r="2"/></svg>"##),
            "amc/captions-bubble.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20.5 14.5a2.5 2.5 0 0 1-2.5 2.5H9l-4.5 3.5V6.5A2.5 2.5 0 0 1 7 4h11a2.5 2.5 0 0 1 2.5 2.5z"/><path d="M8 9.5h3.5M14 9.5h2.5M8 13h5M15.5 13h1"/></svg>"##),
            "amc/ocr.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 8.5V6a1.5 1.5 0 0 1 1.5-1.5h2.5M15.5 4.5H18A1.5 1.5 0 0 1 19.5 6v2.5M19.5 15.5V18a1.5 1.5 0 0 1-1.5 1.5h-2.5M8.5 19.5H6A1.5 1.5 0 0 1 4.5 18v-2.5"/><path d="M8.8 15.8 12 7.8l3.2 8"/><path d="M9.9 13.4h4.2"/></svg>"##),
            "amc/cloud-sync.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M17.5 18.5H18a4 4 0 0 0 .8-7.92A5.5 5.5 0 0 0 8.1 9 4.2 4.2 0 0 0 6 18.5h1.5"/><path d="M14.7 13.8a3.2 3.2 0 1 0 .2 3"/><path d="M15.6 12v2.4h-2.4"/></svg>"##),
            "amc/updates.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M19.5 10a7.8 7.8 0 0 0-14.2-2.2"/><path d="M4.5 4.8v3.6h3.6"/><path d="M4.5 14a7.8 7.8 0 0 0 14.2 2.2"/><path d="M19.5 19.2v-3.6h-3.6"/></svg>"##),
            "amc/keyboard.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="6" width="19" height="12" rx="2.2"/><path d="M6.5 10h.5M10 10h.5M13.5 10h.5M17 10h.5M7 13h.5M10.5 13h.5M14 13h.5M17 13h.5M8.5 15.5h7"/></svg>"##),
            "amc/globe.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4.2" ry="9"/><path d="M3.5 9.2h17M3.5 14.8h17"/></svg>"##),
            "amc/stethoscope.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 4v5a4.5 4.5 0 0 0 9 0V4"/><path d="M9.5 13.5V16a4 4 0 0 0 8 0v-2.5"/><circle cx="17.5" cy="11.5" r="2"/><path d="M4 4h2.5M12.5 4H15"/></svg>"##),
            "amc/film-stack.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M7 4h10"/><path d="M5.5 7h13"/><rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10v11M16 10v11M4 13.7h4M16 13.7h4M4 17.3h4M16 17.3h4"/></svg>"##),
            "amc/volume-on.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2.5 9 2.5 15 6 15 11 19 11 5"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M18.5 5.5a9 9 0 0 1 0 13"/></svg>"##),
            "amc/volume-off.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2.5 9 2.5 15 6 15 11 19 11 5"/><line x1="21" y1="9" x2="15" y2="15"/><line x1="15" y1="9" x2="21" y2="15"/></svg>"##),
            "amc/scissors.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="6.5" cy="6.5" r="2.5"/><circle cx="6.5" cy="17.5" r="2.5"/><line x1="20" y1="5" x2="8.5" y2="15.5"/><line x1="14" y1="14" x2="20" y2="19"/><line x1="8.5" y1="8.5" x2="12" y2="12"/></svg>"##),
            "amc/info.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><line x1="12" y1="16" x2="12" y2="11.5"/><circle cx="12" cy="8.2" r="0.8" fill="currentColor" stroke="none"/></svg>"##),
            "amc/sliders.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="7" x2="20" y2="7"/><circle cx="9" cy="7" r="2" fill="currentColor"/><line x1="4" y1="12" x2="20" y2="12"/><circle cx="15" cy="12" r="2" fill="currentColor"/><line x1="4" y1="17" x2="20" y2="17"/><circle cx="10" cy="17" r="2" fill="currentColor"/></svg>"##),
            "amc/subtitles.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M7 11h4M13 11h4M7 15h6M15 15h2"/></svg>"##),
            "amc/bar-chart.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><line x1="6" y1="19" x2="6" y2="12"/><line x1="10" y1="19" x2="10" y2="6"/><line x1="14" y1="19" x2="14" y2="10"/><line x1="18" y1="19" x2="18" y2="14"/><line x1="3.5" y1="19" x2="20.5" y2="19"/></svg>"##),
            "amc/cloud-upload.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M16.5 18H18a4 4 0 0 0 .8-7.92A5.5 5.5 0 0 0 8.1 8.5 4.2 4.2 0 0 0 6 18h1.5"/><path d="M12 19v-7"/><path d="m9.2 14.8 2.8-2.8 2.8 2.8"/></svg>"##),
            "amc/calendar-tag.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="5" width="17" height="15" rx="2"/><path d="M8 3.5v3M16 3.5v3M3.5 9.5h17"/><path d="M8.5 14h3M8.5 17h6"/></svg>"##),
            "amc/comment.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 14a2 2 0 0 1-2 2H8l-4 4V6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2z"/><path d="M8 9h8M8 12.5h5"/></svg>"##),
            "amc/remove-circle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2.5a9.5 9.5 0 1 0 0 19 9.5 9.5 0 0 0 0-19zm3.53 6.03a.75.75 0 0 1 0 1.06L13.06 12l2.47 2.47a.75.75 0 1 1-1.06 1.06L12 13.06l-2.47 2.47a.75.75 0 0 1-1.06-1.06L10.94 12 8.47 9.53a.75.75 0 0 1 1.06-1.06L12 10.94l2.47-2.47a.75.75 0 0 1 1.06 0z"/></svg>"##),
            "amc/close.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg>"##),
            "amc/waveform.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><line x1="4" y1="10" x2="4" y2="14"/><line x1="8" y1="7" x2="8" y2="17"/><line x1="12" y1="4.5" x2="12" y2="19.5"/><line x1="16" y1="7.5" x2="16" y2="16.5"/><line x1="20" y1="10" x2="20" y2="14"/></svg>"##),
            "amc/plus-filled.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2.5a9.5 9.5 0 1 0 0 19 9.5 9.5 0 0 0 0-19zm.75 5.5v3.25H16a.75.75 0 0 1 0 1.5h-3.25V16a.75.75 0 0 1-1.5 0v-3.25H8a.75.75 0 0 1 0-1.5h3.25V8a.75.75 0 0 1 1.5 0z"/></svg>"##),
            "amc/minus-filled.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2.5a9.5 9.5 0 1 0 0 19 9.5 9.5 0 0 0 0-19zm-4 8.75h8a.75.75 0 0 1 0 1.5H8a.75.75 0 0 1 0-1.5z"/></svg>"##),
            "amc/tag.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2H2v10l9.3 9.3a2 2 0 0 0 2.8 0l6.2-6.2a2 2 0 0 0 0-2.8L12 2z"/><circle cx="7" cy="7" r="1.2" fill="currentColor" stroke="none"/></svg>"##),
            "amc/search.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><line x1="20" y1="20" x2="16.2" y2="16.2"/></svg>"##),
            "amc/folder.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5a2 2 0 0 1 2-2h4.2l2 2h6.8a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-9.5z"/></svg>"##),
            "amc/trash.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>"##),
            "amc/external-link.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>"##),
            "amc/more-horizontal.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="6" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="18" cy="12" r="1.7"/></svg>"##),
            "amc/check.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polyline points="20 6 9 17 4 12"/></svg>"##),
            "amc/clock.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15.5 13.5"/></svg>"##),
            "amc/camera.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="6" width="18" height="14" rx="2"/><path d="M8 6V4.5A1.5 1.5 0 0 1 9.5 3h5A1.5 1.5 0 0 1 16 4.5V6"/><circle cx="12" cy="13" r="3"/></svg>"##),
            "amc/timeline.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="7" height="5" rx="1"/><rect x="13" y="5" width="8" height="5" rx="1"/><rect x="6" y="14" width="12" height="5" rx="1"/><line x1="11" y1="2.5" x2="11" y2="21.5"/></svg>"##),
            "amc/sparkles.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z"/></svg>"##),
            "amc/copy.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>"##),
            "amc/grip-vertical.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="9" cy="6" r="1.6"/><circle cx="15" cy="6" r="1.6"/><circle cx="9" cy="12" r="1.6"/><circle cx="15" cy="12" r="1.6"/><circle cx="9" cy="18" r="1.6"/><circle cx="15" cy="18" r="1.6"/></svg>"##),
            "amc/alert-triangle.svg" => Some(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><circle cx="12" cy="17" r="0.8" fill="currentColor" stroke="none"/></svg>"##),
            _ => None,
        }
    }
}

/// Renders an `AmcIcon` at a given pixel size and tint color.
pub fn icon(which: AmcIcon, size_px: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(which.path())
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(color.into())
}

/// Composite GPUI `AssetSource` combining AMC's vector SVG icons with `gpui_kit::assets::AllAssets`.
pub struct AmcAssets;

impl AssetSource for AmcAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = AmcIcon::svg_bytes(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
