use regex::Regex;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub u64);

impl fmt::Display for WindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

impl Orientation {
    pub fn opposite(self) -> Self {
        match self {
            Orientation::Horizontal => Orientation::Vertical,
            Orientation::Vertical => Orientation::Horizontal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Layout {
    Tiles,
    Accordion,
    Niri,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DefaultContainerOrientation {
    Horizontal,
    Vertical,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardinalDirection {
    Left,
    Down,
    Up,
    Right,
}

impl CardinalDirection {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "left" => Some(Self::Left),
            "down" => Some(Self::Down),
            "up" => Some(Self::Up),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    pub fn orientation(self) -> Orientation {
        match self {
            Self::Left | Self::Right => Orientation::Horizontal,
            Self::Up | Self::Down => Orientation::Vertical,
        }
    }

    pub fn is_positive(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }

    pub fn insertion_offset(self) -> usize {
        if self.is_positive() { 1 } else { 0 }
    }

    pub fn focus_offset(self) -> isize {
        if self.is_positive() { 1 } else { -1 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DfsDirection {
    DfsNext,
    DfsPrev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FocusDirection {
    Cardinal(CardinalDirection),
    DfsNext,
    DfsPrev,
}

impl FocusDirection {
    pub fn parse(s: &str) -> Option<Self> {
        if let Some(c) = CardinalDirection::parse(s) {
            return Some(Self::Cardinal(c));
        }
        match s {
            "dfs-next" => Some(Self::DfsNext),
            "dfs-prev" => Some(Self::DfsPrev),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NextPrev {
    Next,
    Prev,
}

impl NextPrev {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "next" => Some(Self::Next),
            "prev" => Some(Self::Prev),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn adding_offset(self, orientation: Orientation, offset: f64) -> Self {
        match orientation {
            Orientation::Horizontal => Self::new(self.x + offset, self.y),
            Orientation::Vertical => Self::new(self.x, self.y + offset),
        }
    }

    pub fn distance_to(self, other: Self) -> f64 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).sqrt()
    }

    pub fn vector_length(self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width: width.max(0.0),
            height: height.max(0.0),
        }
    }

    pub fn top_left(self) -> Point {
        Point::new(self.x, self.y)
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn min_x(self) -> f64 {
        self.x
    }

    pub fn max_x(self) -> f64 {
        self.x + self.width
    }

    pub fn min_y(self) -> f64 {
        self.y
    }

    pub fn max_y(self) -> f64 {
        self.y + self.height
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.min_x() && p.x <= self.max_x() && p.y >= self.min_y() && p.y <= self.max_y()
    }

    pub fn dimension(self, orientation: Orientation) -> f64 {
        match orientation {
            Orientation::Horizontal => self.width,
            Orientation::Vertical => self.height,
        }
    }

    pub fn orientation(self) -> Orientation {
        if self.width >= self.height {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaseInsensitiveRegex {
    pattern: String,
    regex: Regex,
}

impl CaseInsensitiveRegex {
    pub fn new(pattern: impl Into<String>) -> Result<Self, String> {
        let pattern = pattern.into();
        let compiled = Regex::new(&format!("(?i){pattern}"))
            .map_err(|e| format!("Can't parse '{pattern}' regex: {e}"))?;
        Ok(Self {
            pattern,
            regex: compiled,
        })
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    pub fn as_str(&self) -> &str {
        &self.pattern
    }
}

impl PartialEq for CaseInsensitiveRegex {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for CaseInsensitiveRegex {}

pub const RESERVED_WORKSPACE_NAMES: &[&str] = &[
    "focused",
    "non-focused",
    "visible",
    "invisible",
    "non-visible",
    "active",
    "non-active",
    "inactive",
    "back-and-forth",
    "back_and_forth",
    "previous",
    "prev",
    "next",
    "monitor",
    "workspace",
    "monitors",
    "workspaces",
    "all",
    "none",
    "mouse",
    "target",
];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkspaceName(String);

impl WorkspaceName {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.is_empty() {
            return Err("Empty workspace name is forbidden".to_string());
        }
        if RESERVED_WORKSPACE_NAMES.contains(&raw) {
            return Err(format!("'{raw}' is a reserved workspace name"));
        }
        if raw.contains(',') {
            return Err("Workspace names are not allowed to contain comma".to_string());
        }
        if raw.starts_with('_') {
            return Err("Workspace names starting with underscore are reserved for future use".to_string());
        }
        if raw.starts_with('-') {
            return Err("Workspace names starting with dash are disallowed".to_string());
        }
        if raw.chars().any(|c| c.is_whitespace()) {
            return Err("Whitespace characters are forbidden in workspace names".to_string());
        }
        Ok(Self(raw.to_string()))
    }

    /// Creates a WorkspaceName directly from config keys where upstream does not run WorkspaceName::parse
    /// (for example `persistent-workspaces` or `workspace-to-monitor-force-assignment`).
    pub fn from_unchecked(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkspaceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Logical ordering matching AeroSpace's `StringLogicalSegments`:
/// splits into numeric and non-numeric segments; numeric segments compare by value and sort before string segments.
pub fn compare_logical(a: &str, b: &str) -> Ordering {
    let segs_a = logical_segments(a);
    let segs_b = logical_segments(b);
    for (sa, sb) in segs_a.iter().zip(segs_b.iter()) {
        let ord = match (sa, sb) {
            (LogicalSeg::Num(x), LogicalSeg::Num(y)) => x.cmp(y),
            (LogicalSeg::Num(_), LogicalSeg::Str(_)) => Ordering::Less,
            (LogicalSeg::Str(_), LogicalSeg::Num(_)) => Ordering::Greater,
            (LogicalSeg::Str(x), LogicalSeg::Str(y)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    segs_a.len().cmp(&segs_b.len()).then_with(|| a.cmp(b))
}

#[derive(Debug, PartialEq, Eq)]
enum LogicalSeg<'a> {
    Num(u128),
    Str(&'a str),
}

fn logical_segments(s: &str) -> Vec<LogicalSeg<'_>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let is_digit = bytes[i].is_ascii_digit();
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() == is_digit {
            i += 1;
        }
        let slice = &s[start..i];
        if is_digit {
            if let Ok(n) = slice.parse::<u128>() {
                out.push(LogicalSeg::Num(n));
            } else {
                out.push(LogicalSeg::Str(slice));
            }
        } else {
            out.push(LogicalSeg::Str(slice));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorDescription {
    SequenceNumber(usize),
    Main,
    Secondary,
    Pattern(CaseInsensitiveRegex),
}

impl MonitorDescription {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if let Ok(n) = raw.parse::<i64>() {
            return Self::from_int(n);
        }
        match raw {
            "main" => Ok(Self::Main),
            "secondary" => Ok(Self::Secondary),
            "" => Err("Empty string is an illegal monitor description".to_string()),
            other => Ok(Self::Pattern(CaseInsensitiveRegex::new(other)?)),
        }
    }

    pub fn from_int(n: i64) -> Result<Self, String> {
        if n < 1 {
            Err("Monitor sequence numbers uses 1-based indexing. Values less than 1 are illegal".to_string())
        } else {
            Ok(Self::SequenceNumber(n as usize))
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    /// 1-based monitor ID in sorted monitor order.
    pub id: usize,
    pub name: String,
    pub rect: Rect,
    pub visible_rect: Rect,
    pub is_main: bool,
}

impl MonitorInfo {
    pub fn resolve_description<'a>(
        desc: &MonitorDescription,
        sorted_monitors: &'a [MonitorInfo],
    ) -> Option<&'a MonitorInfo> {
        match desc {
            MonitorDescription::SequenceNumber(n) => sorted_monitors.get(n.checked_sub(1)?),
            MonitorDescription::Main => sorted_monitors.iter().find(|m| m.is_main).or_else(|| sorted_monitors.first()),
            MonitorDescription::Secondary => {
                if sorted_monitors.len() == 2 {
                    sorted_monitors.iter().find(|m| !m.is_main)
                } else {
                    None
                }
            }
            MonitorDescription::Pattern(regex) => {
                sorted_monitors.iter().find(|m| regex.is_match(&m.name))
            }
        }
    }
}
