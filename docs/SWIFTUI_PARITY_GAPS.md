# SwiftUI 4.8.0 parity gaps

Reference: [Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter) `main` at 4.8.0 (`dbce96a`, 2026-12-02). The Swift app has had no commits since, so this list is the complete backlog for feature and UX parity.

Audit date: 2027-01-01. Six area audits compared the Swift sources control by control with the Rust crates. An item was listed only after the matching Rust code had been searched for or read. Swift paths are relative to `Aagedal Media Converter/`; Rust paths are relative to `crates/`.

Sizes: **S** < 50 lines, **M** 50–200, **L** > 200. Status: `[ ]` open, `[x]` done, `[~]` partly done (what's left is noted), `[-]` out of scope or deliberately different.

Progress: sections A–F were worked through on the branch `t3/swiftui-feature-ux-parity` (2027-01-01). Unit tests, build and clippy pass; most items haven't been tried by hand in the GUI yet, and the macOS-only items (D18, D19) haven't been compiled on macOS.

Out of scope for the Rust port, with no Linux equivalent worth building: App Intents, Sparkle auto-install, Liquid Glass, Apple Vision OCR, Parakeet (MLX/CoreML), security-scoped bookmarks, virtual displays.

---

## A. Analysis, history, statistics, metadata

- [x] **A1 VMAF model setting is broken; v1.0.16 models missing.** `4k`/`phone` go straight into `model=version=4k` (`amc-media/src/analytics.rs:449-466`), which is not a valid libvmaf model, so the whole quality run fails. `default` falls back to v0.6.1. Swift has v1.0.16 default/phone/4K plus HFR variants, v0.6.1 and neg (`Logic/Analytics/AnalyticsModels.swift:451-500`). For v1 it converts both inputs to 10-bit and sets `cambi.enc_bitdepth` (`AnalyticsService.swift:611-640`). **M**
- [x] **A2 Quality comparison ignores the trim.** Both inputs start at PTS 0 (`amc-media/src/analytics.rs:409`), so trimmed encodes are scored against the wrong source frames. Swift trims the source to the encode's range (`AnalyticsSourceRange`, `AnalyticsModels.swift:125-145`), adds timing warnings for duration, fps and frame-count mismatches (`:257-278`), and shows a comparison summary. **M**
- [x] **A3 Running one extra metric replaces the earlier results** (`analytics_view.rs:609`). Swift's "Additional Metrics" Run and Run All add to the existing results (`AnalyticsResultsView.swift:771-820`). **S**
- [x] **A4 Silence, Peaks and Phase can't pick a track, mono pair or 5.1 group.** Swift pickers: `SilenceAnalysisView.swift:188`, `AudioPeakAnalysisView.swift:203`, `AudioPhaseAnalysisView.swift:199`. The Rust runners take no selector; `LoudnessAudioSelector` exists but only loudness has it. **M**
- [x] **A5 Loudness analyzes only the default stream.** Swift has analysis cards per track, mono pair or 5.1, a Report picker, and a Presentation/Integrated/True peak grid (`AnalyticsResultsView.swift:179-214, 291, 304`). **L**
- [x] **A6 Black/scene-cut times and EDLs start at 00:00:00:00** instead of the source start timecode (`VideoEventAnalysisView.swift:148, 447-453`; `VideoEventExport.swift:119-131`). **S–M**
- [x] **A7 Scene-cut thumbnails missing** (`VideoEventAnalysisView.swift:246, 359-366`). **M**
- [x] **A8 Bitrate compare stretches a trimmed encode across the source length** (`analytics_view.rs:2920-2935`). Swift plots both files on one seconds axis, has a per-file table (Average/Peak/Lowest/Keyframe interval/Size), and changes the averaging window without rescanning (`BitrateAnalysisView.swift:234, 264, 280-300`). **S–M**
- [x] **A9 Metadata comparison table:**
  - values are truncated, not wrapped;
  - there's no "Copy Value from <file>";
  - rows aren't striped;
  - collapsed sections show no field count;
  - streams have no per-stream header rows with summaries like "AAC · 2 ch · NOR".

  Swift: `ComparisonMetadataView.swift:380, 406, 447-470`; `MetadataTable.swift:148, 210, 329-340`. **M**
- [x] **A10 History entries have no group name** (shown in the row, searchable: `EncodeHistoryOverlay.swift:104, 287`). **S**
- [x] **A11 Statistics period isn't remembered.** Swift default is Month (`StatisticsSettingsView.swift:35`). **S**
- [x] **A12 Metadata file cards have no thumbnail** (`ComparisonMetadataView.swift:312`). **S**
- [x] **A13 Peaks:** no estimated true-peak (4× oversampled) marker mode, no per-channel levels table, no channel-difference threshold (`AudioPeakAnalysisView.swift:248, 268, 281-300`). **M–L**
- [x] **A14 Loudness has no "Audio levels over time" chart** (sample peak + RMS in 100 ms windows; `AnalyticsResultsView.swift:647-672`). **M**
- [x] **A15 Auto-analytics results aren't kept on the queue item.** Switching clips wipes results and cancels running jobs (`analytics_view.rs:312-390`). **M**
- [ ] **A16 Quality inspection has no in-place A/B player.** Clicking a point leaves for the Queue page. There's no bitrate overlay under the quality chart and no XPSNR timeline (`AnalyticsResultsView.swift:992-1230`). **L**
- [x] **A17 Per-analysis JSON exports don't follow Swift's versioned schemas** (`AnalyticsExporter.swift`; `docs/audio-*-report-format.md` in the Swift repo). **M**

  Status: All done. Phase now keeps 4,800-frame energy windows from its sample pass and exports `<file>_audio_phase.json` in Swift's schema 1. Differences: window times start at the first decoded sample, not the file timeline's audio offset; the windows aren't kept in saved reports, so a restored result has to be measured again before export; reports over 100,000 windows can be viewed but not exported.
- [x] **A18 Phase scope (mid/side goniometer) missing** (`AudioPhaseAnalysisView.swift:300-340`). **M**
- [x] **A19 Metadata field coverage:**
  - Source URL, FS date-modified fallback, one timecode row per source;
  - Broadcast Service, Live Photo ID, Warnings;
  - chroma subsampling and location, closed captions;
  - MXF channel label and soundfield group;
  - subtitle SDH;
  - language names.

  Swift: `MetadataTable.swift`. **M–L**

  Status: All done. Closed captions only show when FFmpeg reports them without `-analyze_frames`. Timecode sources are QuickTime tmcd, XMP start/alternate, MXF material/file package (as FFmpeg reports them) and Sony NRT; QuickTime user data and RED R3D timecodes aren't read. Warnings are the lines ffprobe prints while probing. MXF channel labels are linked through the Primer Pack and each descriptor's SubDescriptors, and checked against a bmx-labelled file.
- [x] **A20 C2PA details are thin.** Missing: signer certificate issuer and expiry, signing time, ingredients, AI training/mining, CAWG identity, redactions, edit history, signed thumbnails (`Logic/Metadata/C2PADetails.swift:273-300`). **L** — The parser reads the leaf certificate, the RFC 3161 time, and the ingredient, training-mining, CAWG identity, CreativeWork/IPTC and thumbnail assertions. The metadata view, compare table, text copy and HTML report show Swift's 20 rows in Swift's order, with the signed thumbnails and Swift's three verification links. "Generative AI" now means only Swift's three source types. Dates use the app's `YYYY-MM-DD HH:MM` local format, not Swift's medium date style.
- [ ] **A21 Metadata is a page, not a window that follows the selection** (`MetadataWindowController.swift`). **L**
- [ ] **A22 Statistics can't open in their own window.** Reports are HTML instead of PDF (`StatisticsSettingsView.swift`, `AnalysisReportExportView.swift`). **L**

## B. Trim/preview player, fullscreen, crop, meters

- [x] **B1 Entering crop mode immediately applies a 16:9 crop** (`mpv_preview.rs` `enter_crop_mode`, `PreviewToggleCropMode` arm). Swift opens the controls in Free mode without cropping (`PreviewPlayerView.swift:330-333`). **S**
- [x] **B2 Trim-view gain is clamped to −24…+12 dB.** Swift, the inspector and mpv allow −30…+24 (`MediaAdjustments.swift:112`). **S**
- [x] **B3 Trim points aren't snapped to frames.** They use raw times, a 0.1 s minimum and a 0.02 s untrimmed threshold. Swift's `TrimEditor` snaps to a one-frame grid, the minimum is one frame, and points within half a frame of either end count as untrimmed (`Logic/TrimEditor.swift`). Applies to the trim view and fullscreen. **M**
- [x] **B4 Fullscreen arrow keys:** Swift uses ↑/↓ for ±10 frames and ⌘↑/⌘↓ for volume ±10% (`Logic/KeyboardShortcuts.swift:252-268`). Rust uses ↑/↓ for volume and ⇧↑ for seek. **S**
- [x] **B5 Trim default keys differ, and some commands can't be rebound.**
  - Swift defaults: K toggles play/pause, ⌘L loop, ⌘S screenshot, ⌘F fullscreen, ⌘A meter (`KeyboardShortcuts.swift:206-264`).
  - Hard-coded in Rust, not `ShortcutCommand`s: crop aspect/scale/move, fullscreen prev/next item, Auto Next, Loop Queue.

  **M**
- [x] **B6 Crop controls:**
  - Aspect set should be Free, 21:9, 16:9, 3:2, 4:3, 1:1, 3:4, 2:3, 9:16.
  - Keys: ⌘1 Free, ⌘2–9 ratios, ⌘0 reset, ⌘=/⌘− scale, ⌘-arrows move.
  - X/Y/W/H text fields.
  - Center with no crop should start an 80% box.
  - Ratios should use the display aspect ratio.

  Swift: `CropModels.swift:141-149`, `CropControlsView.swift`. **M**
- [x] **B7 Loop is a single global setting and on by default.** Swift saves it per item, off by default. An untrimmed clip loops the whole file, and fullscreen Auto Next doesn't advance past a looping item. **S–M**
- [x] **B8 No audio-only handling.** Swift shows a black viewport and disables screenshot and crop (`PreviewPlayerContent.swift:88-92`, `PreviewTrimControls.swift:255, 282`). **S–M**
- [x] **B9 Typed timecode jumps parse differently.** Swift's frames mode treats "N" as a frame number and "+N"/"−N" as frame steps; "+..N" also steps by frames; "." separates fields; source TC is subtracted only in SRC mode (`PreviewTrimControls.swift:567-746`). **S**
- [x] **B10 Image-sequence fps list lacks 12, 15, 48 and 59.94.** **S**
- [x] **B11 Volume line:**
  - It should always show when there's a waveform, dashed when export is off.
  - Dragging should enlarge the waveform by 0…+24 dB, saved; double-click resets it.
  - "Apply volume to export" and "Log scale" should sit under the timeline, not in the drawer.
  - "On at 0 dB" should stay on.
  - The line should be dimmed while loudness normalization applies.

  Swift: `PreviewTrimControls.swift:163-176`, `TrimTimelineView.swift:1451-1560`. **M**
- [x] **B12 Main-row In/Out jump buttons with timecodes;** "Generating waveform…" and "No thumbnails" placeholders (`PreviewTrimControls.swift:183-241`, `TrimTimelineView.swift:753, 859`). **S**
- [x] **B13 Waveform drawing:** needs an RMS core, yellow clipping caps with gain applied, channel lane labels and a progressive draw-in. Also, "Lin" is actually sqrt (`TrimTimelineView.swift:1599-1666, 885-898`). **L**

  Status: Done. The trim timeline now draws Swift's vector waveform instead of an FFmpeg `showwavespic` PNG. `amc_core::waveform_envelope` ports `WaveformEnvelope` (the peak and mean-square pyramid), `StreamingWaveformEnvelope` and the `AMCPEAK2` cache. `decode_waveform_envelopes` decodes the stream once, at 48 kHz, and hands over snapshots. Each lane is painted as a pink peak band with a lighter RMS core, and yellow caps mark columns that clip after gain. The part still decoding is dimmed with a spinner. Gain and Lin/Log changes only repaint. The stitching (Merge Clips) timeline draws the same envelope, all channels merged, over each clip's trimmed range (Swift `StitchingClipWaveform`). Before, it stretched the whole file across the block. The fullscreen player's waveform is a Rust extra and still uses a PNG.
- [x] **B14 Audio meter has no per-channel peak/RMS dBFS readouts** and no "Playback β" decoded-level mode (`AudioMeterView.swift:542-570`). **S / M–L**

  Status: Per-channel peak/RMS readouts are done. The "Playback β" mode is deliberately left out. It needs the `amc-meter-history` lavfi option from Swift's patched MPVKit, which timestamps each reading so it can be shown when the playhead reaches it. Stock libmpv rejects that option, and Swift itself then reports the meter as unavailable (`MPVPlayer.swift:87-100`). Without the history, mpv's `af-metadata` readings run seconds ahead of the audio you hear.
- [x] **B15 Audio routing can't drag-reorder output tracks** (multi-select, insertion line) and has no ⌘↑/⌘↓ (`AudioRoutingView.swift:480-495, 658-726`). **M**
- [x] **B16 Trim timeline layout:** should be a 72 px filmstrip stacked above a 66 px waveform, not a 52 px overlay; audio-only clips get a full-height waveform (`TrimTimelineView.swift:155-158, 560-585`). **M**
- [ ] **B17 Inline clip preview player in the download sheet** (`ClipPreviewView.swift`: Space, I/O, ⌥I/⌥O, arrows). **L**

## C. Group editor, merge, camera cards, import

- [x] **C1 Merge compatibility treats 29.97 vs 30 (and 23.976 vs 24) as compatible.** Tolerance is 0.05 (`amc-core/src/merge.rs:271, 452`); Swift uses 0.01. There's also no pixel-aspect-ratio check (`MergeCompatibilityPolicy.swift:179-205`). **S**
- [x] **C2 Saving any edit in a non-merge group resets every clip** (`app_view/init.rs:615-630`). Swift resets only the changed clips. **S**
- [x] **C3 A group can be edited and saved while it is encoding.** Swift disables the editor (`StitchingEditorView.swift:641`). **S**
- [x] **C4 Unsaved group edits are discarded without warning** by Back, Escape or reopening. Swift's editor is bound to the group directly. **M**
- [x] **C5 The editor has no "each clip saved as its own file" mode.** In that mode Swift shows the selected clip's output TC and length and a relative ruler; markers are disabled; there's no merge export panel and no Stream Copy mismatch banner; help text explains the mode (`StitchingEditorView.swift:351-353, 429-562`). **M**
- [x] **C6 Clip edges can't be dragged to trim** (frame-snapped, one undo step per drag; `StitchingEditorView.swift:1748-1775`). **M**
- [x] **C7 Stream Copy timeline edits don't auto-scan or snap to keyframes,** and ripple trims and ranges aren't frame-snapped (`StitchingEditorView.swift:241-290, 599-601, 655-681`). **M–L**
- [x] **C8 Folder import problems:**
  - it drops videos that sit next to two or more numbered stills;
  - it sorts by bytes instead of `sorted_for_import`;
  - drops on a group don't recurse (`app_view/queue.rs:1320-1356, 1525`).

  **S–M**
- [x] **C9 Card-import container picker ignores Settings**, and the Stream Copy extension preview is wrong (`camera_card_view.rs:141, 1069`). **S**
- [x] **C10 P2 rewrap cache is never pruned** (Swift removes rewraps unused for 7 days) and there's no free-space precheck (`P2CardImporter.swift:306-320, 760-764`). **S–M**
- [x] **C11 Recording-day grouping uses the file's date string instead of local time,** and there's no time-zone note (`CameraCardImportView.swift:414-426`). **S**
- [x] **C12 No row notice when an MXF merge falls back to FFmpeg without camera metadata** (`ConversionManager+MergePreparation.swift:53, 241-325`). **M**
- [x] **C13 No Keep/Replace choice when sources already have chapters** (`StitchMarkerExport.swift:259-270`). **S–M**
- [x] **C14 J doesn't play backwards in the timeline editor,** and there's no shuttle speed readout (`StitchingEditorView.swift:1132-1159, 529`). **M**
- [x] **C15 No timecode ruler above the timeline** (`StitchingEditorView.swift:927-954`). **M**
- [x] **C16 Only one clip can be dragged at a time,** with no "Move N clips here" marker (`StitchingEditorView.swift:967-988, 1528-1568`). **S–M**
- [x] **C17 Editor clip rows lack per-clip actions:** trim window, fullscreen, metadata, move out of group, output name (`GroupEditorWindow.swift:521-755`). **M**
- [x] **C18 Force Merge from card import doesn't create a queued conformance-merge group;** upload and auto-encode are dropped (`ContentView.swift:1880-1930`). **S–M**
- [x] **C19 P2 cards are only handled inside Memory Card Import.** Queue drops, group drops, Add Files and folders with several cards add raw files; the P2 progress overlay is never driven (`P2CardImporter.swift:221-330`). **L**
- [x] **C20 Auto-split clusters by order, not by format across the card;** group names should be format-based (`ContentView.swift:1784-1826`). **M**
- [x] **C21 Timeline preview has a stereo meter only,** with no multi-mono track pick (`StitchingEditorView.swift:1841-1849`). **M**

## D. Main window

- [x] **D1 New Encoding Group (⌘N)** should create an *empty* group with default settings and select it, with a "Scroll to group" toast. Rust moves all waiting clips or opens a picker (`app_view/queue.rs:1443-1520`). **S**
- [x] **D2 Missing main-window commands:**
  - ⌘R reset selected, ⌘⇧R reset all, ⌥D deselect all;
  - ⌘U upload, ⌘⌥U source upload, ⌘⌥T transcription;
  - ⌘E auto-encode downloads, ⌘⇧C Capture, ⌃K Shortcuts settings;
  - ⌘⌫ remove;
  - ⌃M should mute every selected item.

  Defaults differ from Swift too: ⌘R is next tip (Swift ⌃R), ⌘I toggles the inspector (Swift import), ⌘W opens the watch drawer. **M**
- [x] **D3 Watch Mode can't be toggled in one step** (toolbar, ⌥W). With no folder set, there's no folder picker (`ConversionToolbarView.swift:67-72`). **S**
- [x] **D4 Start doesn't check that output folders are writable** (`ContentView.swift:3246-3349`). **S–M**
- [x] **D5 The preset can be changed while encoding** (`ConversionToolbarView.swift:124`). **S**
- [x] **D6 Quit-while-encoding dialog** lacks the count, the Last Session text and "Don't ask again" (`App.swift:382-396`). **S**
- [x] **D7 ⌥I with several clips selected** should open the metadata comparison. **S**
- [x] **D8 No per-row "Cancel analytics" button** (`VideoFileCellView+Actions.swift:210-212`). **S**
- [x] **D9 UI text that doesn't track state or settings:**
  - shortcut labels are hard-coded ("Control + R", "(Ctrl+P)") instead of reading the bindings;
  - Play and Reset tooltips don't change with state;
  - tips advance in order instead of randomly.

  **S**
- [x] **D10 Recursive encoding can't take an exact number** (Swift: 2–100 dialog, row button; `VideoFileCellView.swift:1745`). **S**
- [x] **D11 Groups and single clips can't share one interleaved queue order.** Arrow navigation order is also reversed relative to the display (`VideoQueueTableView.swift:209, 727-762`). **L**

  Status: Done. The queue keeps one order for single clips and groups (Swift `queueOrder`). New clips and groups go to the end. A group can be dragged onto a clip, onto another group, or onto the end zone. Clips dragged between rows land next to the target, even past groups. Cmd+↑/↓ moves the selected clips past single clips and whole groups alike. The order is used by:
  - arrow keys, Shift-click ranges, scroll-to-row and the fullscreen playlist;
  - undo and redo;
  - the saved last session. Older snapshots without an order restore with groups first, as before.

  Start works through the queue in that order: each merge group, per-clip group or single clip runs where it sits, instead of all groups before all single clips. Merge Clips puts its `_merge` group where the first merged clip was. Rust-specific: Ungroup (menu, group card or Delete Group's "Ungroup Instead") puts the clips where the group was, can be undone, and is refused while the group is encoding; Swift has no Ungroup action.
- [x] **D12 Queue drag & drop:** should carry the whole selection, let a grouped clip be dragged out, and clear the clip's preset when it's dropped into a group (`VideoQueueTableView.swift:639-762`). **M**
- [x] **D13 No queue-level Merge Clips toggle (⌥M)** with a compatibility reason tooltip; Rust opens the Merge page instead. Decided 2027-01-01: build Swift's toolbar toggle and match its look and behaviour; ⌥M toggles it. The Merge page stays reachable from the Tools menu. **M–L**

  Status: one difference from Swift. At Start, the clips are moved into a visible `<first clip>_merge` Encoding Group, which is then encoded. Swift merges them without creating a group.
- [x] **D14 Agent/MCP jobs don't appear in the queue** (`ContentView.swift:2425-2575`). **L**

  Status: Done. Conversions started by an agent (`submit_conversion` and `convert_media`) show as queue rows after the queue's own rows. Each row has an Agent tag, the source name, a status chip, a progress bar with speed and ETA, and the output path or error. It offers Cancel while running, and Reveal and Remove when finished. The rows follow the queue's status filter and search. Like Swift, running jobs and jobs that finished since a minute before launch are shown. The MCP server runs in its own process, so the app polls its `mcp_jobs.json` once a second. The server now saves progress about once a second and the Running state, and `convert_media` calls are recorded too. Cancel works by creating `mcp_job_cancels/<job id>`, which the server checks every 250 ms. Rust-specific: agent jobs don't drive the toolbar's Start/Stop or the overall progress bar, because they run outside the app's conversion engine. The MCP unit tests now write their jobs under `target/` instead of the real config folder.
- [x] **D15 Launcher progress** (Unity `LauncherEntry` D-Bus; Swift Dock progress). Platform-equivalent. **S–M**

  Status: Unity `LauncherEntry` over D-Bus, with `--talk-name=com.canonical.Unity` in the Flatpak manifest. macOS Dock progress isn't built.
- [x] **D16 Settings changed on another machine aren't picked up live,** and there's no toast. **M**

  Status: Done. Sync snapshots now record the machine that wrote them. While the app runs, the sync file is checked every 3 s. A snapshot from another machine is applied through the Settings view, keeping local paths and the sync configuration and backing up the current settings first. A "Settings updated from <machine>" notice then shows at the top for 4 s. Swift watches the folder instead of polling. Polling also works on network and FUSE sync folders.
- [-] **D17 Dropping a URL or text onto the queue doesn't start a download.** **M**

  Not a gap. Swift registers `.url`/`.plainText` drops, but `importProviders` keeps only `url.isFileURL` (`VideoFileListView.swift`), so web links are ignored there too. GPUI also discards non-file drops on Linux.
- [x] **D18 macOS menu** lacks New Encoding Group, Validate DCP, Export/Import Settings and Show Metadata, and shows no shortcuts. **S**
- [x] **D19 macOS: closing the main window loses the queue.** Swift hides the window instead. **S–M**

## E. Settings and presets

- [x] **E1 H.264, H.265 and AV1 share one set of options.** Changing the H.265 CRF also changes H.264 and AV1 (`settings_view/presets.rs:1027`, `amc-core/src/preset.rs:1934-1940`). Swift stores each codec separately (`PresetSettingsView.swift:805-1240`). **M–L**
- [x] **E2 A stray waveform "Custom Hex Colors" row** appears in TV AVC-Intra, Animated Still and DCP details (`settings_view/presets.rs:2182, 2792, 3571`). **S**
- [x] **E3 Agent Access help text says an empty folder list is "Unrestricted",** but the policy denies everything (`settings_view/tools_agent.rs:555`, `amc-mcp/src/policy.rs:146`). **S**
- [x] **E4 Per-preset "Export matte sidecar when alpha would be lost" doesn't exist** (`PresetSettingsView.swift:208, 2310-2340`). **L**

  Status: Done for source alpha. The toggle appears for the same presets as in Swift. When the source has alpha and the export drops it, a second FFmpeg pass writes `<output>_matte.<ext>`. It reuses the main command's inputs, trim, encoder settings and video filters, adds `alphaextract` before any hardware upload, and leaves out audio and subtitles. If the matte pass fails, the export still succeeds, with a warning. Swift's waveform fill + matte case doesn't apply: a transparent Waveform Video always exports ProRes 4444 with alpha here.
- [x] **E5 DCP options missing:** scaling mode (Fit letterbox / Fill crop) and Keep JP2 images (`PresetSettingsView.swift:523, 534`). **M**
- [x] **E6 IMF options missing:**
  - resolution, frame rate, J2K colour, bitrate, scaling;
  - a separate ProRes profile picker;
  - the experimental warning.

  Swift: `PresetSettingsView.swift:548-720`. **M–L**
- [x] **E7 Audio Only preset:** no bitrate picker, and no MP4 codec choice between AAC and PCM 16/24/32 (`PresetSettingsView.swift:739-800`). **S–M**
- [ ] **E8 Settings pane contents are English-only.** `tr()` is used only for tab names (`settings_view/*.rs`). **L**
- [ ] **E9 No transcription engine picker and no Nemotron / NeMo Speech path** (`TranscriptionSettingsView.swift:15-150`). Parakeet is out of scope. **L**
- [~] **E10 No word-timing aligner catalog:** per-language wav2vec2 downloads, 8/16-bit precision, Install from File (`WhisperSettingsView.swift:659-730`). **M–L**

  Status: Done apart from the 8-bit choice. Settings › Transcription lists Swift's nine aligners under "wav2vec2 Alignment", with the same ids and languages: Norwegian Bokmål and Nynorsk, Swedish, English, German, Spanish, French, Italian and Portuguese. Each row has a license link, size, Download with progress and Cancel, Ready, and Delete, plus "Install from Folder…". Downloads come from HuggingFace at pinned revisions, and each model's weights are checked against a SHA-256. For the jonatasgrosman models the pin is the safetensors PR commit, because `main` only has `pytorch_model.bin`. Transcription picks the aligner for the transcript's language: English when translating, else the chosen language, else the one whisper.cpp or Python Whisper reports detecting. Languages without an aligner fall back to a model folder the user chose, as before. Rust-specific:
  - The models are the HuggingFace F32 originals. The large ones are about 1.26 GB each (Swift's 8-bit Core ML archives are about 272 MB), and there is no 8/16-bit picker.
  - Install takes a folder of HuggingFace files instead of Swift's zip archive, and only accepts weights whose checksum is in the catalog.
- [ ] **E11 No speaker-diarization model download,** and the automatic pipeline never assigns speakers (`SpeakerDiarizer.swift`, `amc-media/src/transcription.rs:797-812`). **L**
- [x] **E12 Managed tools lack:**
  - auto-update;
  - a Version picker keeping the last 3 installed, where pinning pauses updates;
  - a yt-dlp-rs status row.

  Swift: `ManagedToolVersionControls.swift`. **M–L**

  Status: Done. yt-dlp, Deno and yt-dlp-rs download into `versions/<tool>/<version>/`, with `<managed dir>/<tool>` linked to the active version. Older plain-file downloads move into that layout. Releases come from the GitHub API, and each download is checked against the published SHA-256 and its `--version` output. Settings › Downloads has "Update automatically" per tool, a Version row (Newest, the downloaded versions, and the bundled yt-dlp-rs), and Swift's note that automatic updates pause while a version is pinned. It also has a yt-dlp-rs row with status, Download/Update and Override. The scheduler runs 45 s after launch and then hourly. It checks each tool at most once a day and waits for running web downloads to finish before switching. The last 3 downloads are kept. Pins and last-check times stay on each machine; the auto-update toggles sync. Rust-specific: with "Prefer yt-dlp-rs" on and no copy found, the scheduler installs yt-dlp-rs, since Swift always bundles one.
- [x] **E13 Waveform settings lack:**
  - Frequency distribution (Log/Mel/Linear);
  - a free aspect ratio × short edge;
  - a custom hex input for the foreground gradient.

  Swift: `WaveformSettingsView.swift:201-275`. **M**

  Status: All done. Distribution (Logarithmic / Mel Scale / Linear, default Mel like Swift) sits in Audio Waveform and Presets › Waveform Video, and applies to native waveform videos and the trim player's spectrum. The band choices now match Swift's 16/24/32/48/64.
- [x] **E14 Shortcut presets lack:**
  - active-preset tracking with a "Modified" badge;
  - Save, Save As, Rename, Revert to Saved;
  - a discard prompt;
  - a Category filter.

  Swift: `ShortcutsSettingsView.swift:108-178, 370`. **M**
- [x] **E15 Upload passwords are stored in plaintext in settings.toml.** Platform-equivalent fix: Secret Service via `keyring`. **M**

  Status: On Linux, upload passwords and S3 secret keys live in the desktop keyring (Secret Service, or the secret portal inside Flatpak) through `oo7`, which GPUI already uses. settings.toml keeps a `secrets_in_keyring` marker per profile instead. Plaintext secrets move into the keyring at launch. Each write is read back before the plaintext is dropped. Edits on the Upload page or in Settings are saved after 750 ms of quiet. Removing a profile deletes its secrets. The headless CLI (auto-upload) and MCP (`upload_rclone`) read the keyring too. If the keyring is locked or missing, secrets stay in plaintext as before, and the move is retried at the next launch. macOS and Windows still store them in plaintext.
- [x] **E16 FileZilla import has no per-site selection sheet** (`FileZillaImportSheet.swift`). **S–M**
- [-] **E17 Screen Capture settings** have no Output Folder section (Reveal/Change/Reset) and no "Hide app window" (`ScreenCaptureSettingsView.swift:88-128`). **S**

  Status: Output Folder section is done. "Hide app window" isn't built: Swift excludes the app from ScreenCaptureKit's content filter, and none of the Linux recorders (gpu-screen-recorder, wl-screenrec, wf-recorder, x11grab) can leave one application's windows out.
- [x] **E18 Old-encode cleanup** should live under General › Output Location with 1/3/7/14/31 days, an error label and Retry (`GeneralSettingsView.swift:159-196`). **S**
- [x] **E19 "Show in file manager" buttons are missing** for the output folder, preview cache, screenshot folder (plus Reset) and download folder. **S**
- [x] **E20 Settings window:** no sidebar collapse and no ⌃1…0 / ⌃A / ⌃K tab shortcuts (`SettingsView.swift:758-845`). **S**
- [x] **E21 Settings search misses many setting names** (`settings_view/mod.rs:183-441`). **S–M**
- [x] **E22 File names:** no free-form date pattern with live preview, no numeric counter field, no help text (`FileNameSettingsView.swift:104-140`). **S**
- [x] **E23 Manual Backup** (Export/Import Settings, Reveal Backups) belongs in the Sync pane. **S**

## F. Downloads, uploads, screen capture

- [x] **F1 Stopping a live recording or download deletes it.** Swift has Stop (keep the file; pressing again forces it) and Cancel (discard) (`VideoFileCellView+Actions.swift:178-190`, `DownloadManager.swift:1107`). **M**
- [x] **F2 Scheduled live streams and premieres have no waiting state.** Swift passes `--wait-for-video`, shows an UPCOMING pill and "Stream starts HH:MM", and keeps the machine awake until an hour before the start (`YTDLPService.swift:1265`, `DownloadManager.swift:1044-1064, 1304-1321`). **M**
- [x] **F3 Queue rows never show live upload status.** Swift shows UPLOADING / UPLOADED / UPLOAD ERR with progress and the error. A plain click on the row icon should toggle upload, ⌥-click should upload the source, and ⌥-click on a group should retry failed uploads (`VideoFileCellView+Actions.swift:106-111, 221-223`; `VideoQueueTableView.swift:1287-1297, 1485-1498`). **M**
- [x] **F4 Failed download rows have no Retry or Redownload,** and "File already exists" isn't detected (`DownloadManager.swift:899-904, 1132, 1164`). **M**
- [x] **F5 The growing-file live recording setting only adds `--no-part`.** Swift routes to yt-dlp-rs `--growing-file` with `.mov` output, points row actions at the growing file, and shows LIVE plus recorded duration and size (`YTDLPService.swift:1128-1150, 1246-1251`). **M–L**
- [x] **F6 Playlist entries aren't added as queue rows up front.** Also missing: per-row skip, "Cancel Remaining Playlist Downloads", and an inline picker in the URL overlay (`DownloadManager.swift:515-620`). **M–L**
- [x] **F7 No Instagram carousel / X multi-video post picker** (`URLInputOverlay.swift:29-33, 579-640`). **M**
- [x] **F8 Downloader fallback reason isn't shown on rows** (`VideoFileCellView+Actions.swift:267-282`). **S**
- [x] **F9 Scheduled downloads offer relative delays only;** rows don't return to the queue after relaunch (`URLInputOverlay.swift:422-455`, `DownloadManager.swift:323`). **M**
- [x] **F10 No per-row auto-encode toggle for downloads** (`VideoFileCellView+Actions.swift:52-59`). **S–M**
- [x] **F11 A late-starting scheduled screen recording doesn't stop at its planned end** (`capture_view.rs:612-615, 780-786`; Swift `CaptureControlPanelView.swift:1225-1229`). **S**
- [x] **F12 The display isn't kept awake during a screen recording.** The guard is dropped as the recording starts, and on macOS `caffeinate` lacks `-d` (`ScreenCaptureManager.swift:589`). **S**
- [x] **F13 Saved-captures list:** should be limited to the current session, with "Add All to Encoding Queue" and "Show in folder" (`CaptureOverlayWindowController.swift:443-471`). **S**
- [x] **F14 Scheduled recordings can't be edited;** there's no "Stops at HH:MM" and no suggested start after the last entry (`CaptureControlPanelView.swift:1051-1136`, `ScheduledCaptureQueue.swift:115-121`). **M**
- [x] **F15 No recording status or controls outside the Capture page** (title-bar pill with elapsed time, Stop, Extend; Swift menu-bar item). **M**
- [x] **F16 No region aspect-ratio lock** (16:9, 9:16, 1:1, 3:2, 2:3, 4:3, 3:4) (`CaptureControlPanelView.swift:829-873`). **M**
- [x] **F17 No system-audio or microphone level meters in capture** (`CaptureModeView.swift:285-302`). **M**

  Status: Done. The Capture page shows L/R sample-peak meters for System Audio and Microphone, using Swift's -50…0 dB scale and green, yellow and red gradient. The levels come from a `parec` recorder, or from FFmpeg's PulseAudio input when `parec` is missing, at 50 ms readings. A source is metered only while it's enabled, so the microphone isn't opened unless it will be recorded, and a source that's off is dimmed. The meters stop when the page isn't shown. The meters are horizontal, to fit the Rust form layout; Swift's sit as two tall bars beside the preview.
- [ ] **F18 No multi-display recording.** Platform-equivalent. **L**
- [x] **F19 No per-app audio exclusion.** Platform-equivalent: gpu-screen-recorder `app-inverse:`. **M**

  Status: Done, for sound only. With GPU Screen Recorder, the Capture page shows an "Exclude Sound" row that lists the apps playing sound (`--list-application-audio`) and the apps already excluded, with Refresh and Clear All. The choice is saved as `CaptureSettings.excluded_audio_apps`. The system audio track then records `app-inverse:a|app-inverse:b`, meaning every app except those, instead of the output device. The microphone stays its own track. Other backends show a warning that they record all system audio. Swift's picker also hides those apps' windows; that isn't possible here (see E17). The System Audio level meter still follows the output device, so it includes the excluded apps.

## Follow-ups found while reviewing the parity work

These are smaller problems that reviewers noticed and that weren't fixed on the parity branch.

- **Shortcuts:** the Alt+click row actions may be taken by window managers that move windows with Alt+drag (Xfce, Openbox, KDE Plasma 5).
- **Untested platforms:**
  - The Windows local-time code, used for scheduling and date patterns, has only been type-checked.
  - The macOS-only items (D18, D19) haven't been compiled on macOS.
- **Trim player:** pressing Space, J/K/L, a frame step or slow shuttle while a clip is still loading copies mpv's placeholder playhead of 0 into the view (`self.state = guard.state()` in `mpv_preview.rs` and `fullscreen_player.rs`). I/O pressed after that marks 0. These calls need the same rule as the poll loop: keep the current position until mpv reports one.
- **Possible issues, not confirmed:**
  - P2 files still being prepared come back into the main queue when the session is restored. That happens even if they were dropped on a group or came from a watch folder, which also loses its auto-convert.
  - The empty-state Restore button checks whether files exist on every frame, which can stall on a hung network mount.
  - Remuxed MPEG-TS merge segments need extra disk space that the space check doesn't count.
  - `clear_before_quit` doesn't wait when a hide is queued but not yet delivered.
  - Concat group merges with a custom preset still use the shared audio bitrate.
