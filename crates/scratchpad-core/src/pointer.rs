use crate::editor::LineAffinity;
use crate::model::Position;

/// Single source of truth classifying a point in the editor window.
/// Adding a variant forces `cursor()` and pointer dispatch to handle it explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorHitRegion {
    Text,
    CodeText,
    Checkbox { block: usize },
    Link { block: usize },
    FootnoteRef { block: usize },
    HorizontalRule { block: usize },
    GutterOrMargin,
    EmptyCanvas,
    Scrollbar,
    Popover,
    WindowDragChrome,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCursor {
    Arrow,
    IBeam,
    PointingHand,
    Move,
}

impl EditorHitRegion {
    pub const fn cursor(self) -> EditorCursor {
        match self {
            Self::Text | Self::CodeText | Self::GutterOrMargin | Self::EmptyCanvas => {
                EditorCursor::IBeam
            }
            Self::Checkbox { .. } | Self::Link { .. } | Self::FootnoteRef { .. } => {
                EditorCursor::PointingHand
            }
            Self::HorizontalRule { .. } | Self::Scrollbar | Self::Popover | Self::Outside => {
                EditorCursor::Arrow
            }
            Self::WindowDragChrome => EditorCursor::Move,
        }
    }

    pub const fn all_canonical() -> &'static [Self] {
        &[
            Self::Text,
            Self::CodeText,
            Self::Checkbox { block: 0 },
            Self::Link { block: 0 },
            Self::FootnoteRef { block: 0 },
            Self::HorizontalRule { block: 0 },
            Self::GutterOrMargin,
            Self::EmptyCanvas,
            Self::Scrollbar,
            Self::Popover,
            Self::WindowDragChrome,
            Self::Outside,
        ]
    }

    const fn click_kind(self) -> Option<u8> {
        match self {
            Self::Text
            | Self::CodeText
            | Self::Link { .. }
            | Self::FootnoteRef { .. }
            | Self::GutterOrMargin
            | Self::EmptyCanvas => Some(1),
            Self::HorizontalRule { .. } => Some(2),
            Self::Checkbox { .. }
            | Self::Scrollbar
            | Self::Popover
            | Self::WindowDragChrome
            | Self::Outside => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectGranularity {
    Char,
    Word,
    Line,
    Document,
}

impl SelectGranularity {
    pub const fn from_click_count(count: u8) -> Self {
        match count % 4 {
            1 => Self::Char,
            2 => Self::Word,
            3 => Self::Line,
            _ => Self::Document,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorSeed {
    pub granularity: SelectGranularity,
    pub start: Position,
    pub end: Position,
}

impl AnchorSeed {
    pub fn new(granularity: SelectGranularity, a: Position, b: Position) -> Self {
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        Self {
            granularity,
            start,
            end,
        }
    }

    /// Computes `(anchor, head)` extending from the seed while keeping the seed selected on reversal.
    pub fn extend_to(self, target_start: Position, target_end: Position) -> (Position, Position) {
        let (t_lo, t_hi) = if target_start <= target_end {
            (target_start, target_end)
        } else {
            (target_end, target_start)
        };
        if t_lo < self.start {
            (self.end, t_lo)
        } else if t_hi > self.end {
            (self.start, t_hi)
        } else {
            (self.start, self.end)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClickRecord {
    pub time_ms: u64,
    pub x: i32,
    pub y: i32,
    pub block: usize,
    pub kind: u8,
    pub count: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragSession {
    pub seed: AnchorSeed,
    pub last_pos: Position,
    pub last_affinity: LineAffinity,
    pub auto_scroll_dir: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PointerState {
    #[default]
    Idle,
    PendingCheckbox {
        block: usize,
    },
    Selecting(DragSession),
    WindowDrag {
        grab_frac_x: f32,
        grab_offset_y_logical: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerTarget {
    pub region: EditorHitRegion,
    pub pos: Position,
    pub affinity: LineAffinity,
    pub word_range: (Position, Position),
    pub line_range: (Position, Position),
    pub doc_range: (Position, Position),
}

impl PointerTarget {
    pub fn range_for(self, granularity: SelectGranularity) -> (Position, Position) {
        match granularity {
            SelectGranularity::Char => (self.pos, self.pos),
            SelectGranularity::Word => self.word_range,
            SelectGranularity::Line => self.line_range,
            SelectGranularity::Document => self.doc_range,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerDownInput {
    pub target: PointerTarget,
    pub shift: bool,
    pub ctrl: bool,
    pub current_anchor: Position,
    pub x: i32,
    pub y: i32,
    pub now_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowDragAction {
    Move {
        grab_frac_x: f32,
        grab_offset_y_logical: f32,
    },
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointerEffects {
    pub selection: Option<(Position, Position, LineAffinity)>,
    pub toggle_checkbox: Option<usize>,
    pub open_link: Option<usize>,
    pub open_footnote: Option<usize>,
    pub window_drag: Option<WindowDragAction>,
    pub auto_scroll_dir: i8,
    pub clear_marked_range: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    Blur,
    Escape,
    CaptureLost,
    TabChange,
    DocMutated,
    KeyboardNav { extend: bool },
}

#[derive(Debug, Clone)]
pub struct PointerGestureMachine {
    state: PointerState,
    last_click: Option<ClickRecord>,
    active_seed: Option<AnchorSeed>,
    dbl_click_ms: u64,
    dbl_click_slop_x: i32,
    dbl_click_slop_y: i32,
}

impl Default for PointerGestureMachine {
    fn default() -> Self {
        Self::new(500, 4, 4)
    }
}

impl PointerGestureMachine {
    pub const fn new(dbl_click_ms: u64, dbl_click_slop_x: i32, dbl_click_slop_y: i32) -> Self {
        Self {
            state: PointerState::Idle,
            last_click: None,
            active_seed: None,
            dbl_click_ms,
            dbl_click_slop_x,
            dbl_click_slop_y,
        }
    }

    pub const fn state(&self) -> PointerState {
        self.state
    }

    pub const fn is_idle(&self) -> bool {
        matches!(self.state, PointerState::Idle)
    }

    pub const fn is_selecting(&self) -> bool {
        matches!(self.state, PointerState::Selecting(_))
    }

    pub const fn is_window_dragging(&self) -> bool {
        matches!(self.state, PointerState::WindowDrag { .. })
    }

    pub const fn active_seed(&self) -> Option<AnchorSeed> {
        self.active_seed
    }

    pub const fn auto_scroll_dir(&self) -> i8 {
        match self.state {
            PointerState::Selecting(s) => s.auto_scroll_dir,
            _ => 0,
        }
    }

    pub fn set_double_click_params(&mut self, interval_ms: u64, slop_x: i32, slop_y: i32) {
        self.dbl_click_ms = interval_ms.max(50);
        self.dbl_click_slop_x = slop_x.max(2);
        self.dbl_click_slop_y = slop_y.max(2);
    }

    pub fn start_window_drag(&mut self, grab_frac_x: f32, grab_offset_y_logical: f32) {
        self.last_click = None;
        self.state = PointerState::WindowDrag {
            grab_frac_x: grab_frac_x.clamp(0.0, 1.0),
            grab_offset_y_logical: grab_offset_y_logical.max(0.0),
        };
    }

    pub fn pointer_down(&mut self, input: PointerDownInput) -> PointerEffects {
        let PointerDownInput {
            target,
            shift,
            ctrl,
            current_anchor,
            x,
            y,
            now_ms,
        } = input;
        let mut effects = PointerEffects::default();
        if let PointerState::WindowDrag { .. } = self.state {
            effects.window_drag = Some(WindowDragAction::End);
        }
        self.state = PointerState::Idle;

        match target.region {
            EditorHitRegion::Checkbox { block } => {
                self.last_click = None;
                self.state = PointerState::PendingCheckbox { block };
                return effects;
            }
            EditorHitRegion::Link { block } if ctrl && !shift => {
                self.last_click = None;
                effects.open_link = Some(block);
                effects.clear_marked_range = true;
                return effects;
            }
            EditorHitRegion::FootnoteRef { block } if ctrl && !shift => {
                self.last_click = None;
                effects.open_footnote = Some(block);
                effects.clear_marked_range = true;
                return effects;
            }
            EditorHitRegion::Scrollbar
            | EditorHitRegion::Popover
            | EditorHitRegion::WindowDragChrome
            | EditorHitRegion::Outside => {
                self.last_click = None;
                return effects;
            }
            EditorHitRegion::Text
            | EditorHitRegion::CodeText
            | EditorHitRegion::Link { .. }
            | EditorHitRegion::FootnoteRef { .. }
            | EditorHitRegion::HorizontalRule { .. }
            | EditorHitRegion::GutterOrMargin
            | EditorHitRegion::EmptyCanvas => {}
        }

        effects.clear_marked_range = true;

        if shift {
            self.last_click = None;
            let seed = self.active_seed.unwrap_or_else(|| {
                AnchorSeed::new(SelectGranularity::Char, current_anchor, current_anchor)
            });
            let (t_lo, t_hi) = target.range_for(seed.granularity);
            let (anchor, head) = seed.extend_to(t_lo, t_hi);
            self.active_seed = Some(seed);
            self.state = PointerState::Selecting(DragSession {
                seed,
                last_pos: target.pos,
                last_affinity: target.affinity,
                auto_scroll_dir: 0,
            });
            effects.selection = Some((anchor, head, target.affinity));
            return effects;
        }

        let Some(kind) = target.region.click_kind() else {
            self.last_click = None;
            return effects;
        };
        let count = self.advance_click(now_ms, x, y, target.pos.block, kind);
        let granularity = if matches!(target.region, EditorHitRegion::HorizontalRule { .. }) {
            SelectGranularity::Char
        } else {
            SelectGranularity::from_click_count(count)
        };
        let (s_lo, s_hi) = target.range_for(granularity);
        let seed = AnchorSeed::new(granularity, s_lo, s_hi);
        self.active_seed = Some(seed);
        self.state = PointerState::Selecting(DragSession {
            seed,
            last_pos: target.pos,
            last_affinity: target.affinity,
            auto_scroll_dir: 0,
        });
        effects.selection = Some((seed.start, seed.end, target.affinity));
        effects
    }

    pub fn pointer_move(
        &mut self,
        target: PointerTarget,
        left_pressed: bool,
        auto_scroll_dir: i8,
    ) -> PointerEffects {
        let mut effects = PointerEffects::default();
        match self.state {
            PointerState::Idle => {}
            PointerState::PendingCheckbox { .. } => {
                if !left_pressed {
                    self.state = PointerState::Idle;
                }
            }
            PointerState::WindowDrag {
                grab_frac_x,
                grab_offset_y_logical,
            } => {
                if !left_pressed {
                    self.state = PointerState::Idle;
                    effects.window_drag = Some(WindowDragAction::End);
                } else {
                    effects.window_drag = Some(WindowDragAction::Move {
                        grab_frac_x,
                        grab_offset_y_logical,
                    });
                }
            }
            PointerState::Selecting(mut session) => {
                if !left_pressed {
                    self.state = PointerState::Idle;
                    return effects;
                }
                let dir = auto_scroll_dir.clamp(-1, 1);
                session.auto_scroll_dir = dir;
                session.last_pos = target.pos;
                session.last_affinity = target.affinity;
                self.state = PointerState::Selecting(session);
                let (t_lo, t_hi) = target.range_for(session.seed.granularity);
                let (anchor, head) = session.seed.extend_to(t_lo, t_hi);
                effects.selection = Some((anchor, head, target.affinity));
                effects.auto_scroll_dir = dir;
                effects.clear_marked_range = true;
            }
        }
        effects
    }

    pub fn pointer_up(&mut self, region: EditorHitRegion) -> PointerEffects {
        let mut effects = PointerEffects::default();
        match self.state {
            PointerState::Idle => {}
            PointerState::PendingCheckbox { block } => {
                self.state = PointerState::Idle;
                if matches!(region, EditorHitRegion::Checkbox { block: b } if b == block) {
                    effects.toggle_checkbox = Some(block);
                    effects.clear_marked_range = true;
                }
            }
            PointerState::Selecting(_) => {
                self.state = PointerState::Idle;
            }
            PointerState::WindowDrag { .. } => {
                self.state = PointerState::Idle;
                effects.window_drag = Some(WindowDragAction::End);
            }
        }
        effects
    }

    pub fn cancel(&mut self, reason: CancelReason) -> PointerEffects {
        let mut effects = PointerEffects::default();
        if let PointerState::WindowDrag { .. } = self.state {
            effects.window_drag = Some(WindowDragAction::End);
        }
        self.state = PointerState::Idle;
        match reason {
            CancelReason::KeyboardNav { extend: true } => {
                self.last_click = None;
            }
            CancelReason::Blur
            | CancelReason::Escape
            | CancelReason::CaptureLost
            | CancelReason::TabChange
            | CancelReason::DocMutated
            | CancelReason::KeyboardNav { extend: false } => {
                self.last_click = None;
                self.active_seed = None;
            }
        }
        effects
    }

    fn advance_click(&mut self, now_ms: u64, x: i32, y: i32, block: usize, kind: u8) -> u8 {
        if let Some(prev) = self.last_click {
            let dt = now_ms.saturating_sub(prev.time_ms);
            let dx = x.saturating_sub(prev.x).abs();
            let dy = y.saturating_sub(prev.y).abs();
            if now_ms >= prev.time_ms
                && dt <= self.dbl_click_ms
                && dx <= self.dbl_click_slop_x
                && dy <= self.dbl_click_slop_y
                && prev.block == block
                && prev.kind == kind
            {
                let next = (prev.count % 4) + 1;
                self.last_click = Some(ClickRecord {
                    time_ms: now_ms,
                    x,
                    y,
                    block,
                    kind,
                    count: next,
                });
                return next;
            }
        }
        self.last_click = Some(ClickRecord {
            time_ms: now_ms,
            x,
            y,
            block,
            kind,
            count: 1,
        });
        1
    }
}
