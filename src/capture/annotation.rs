//! 标注保存在屏幕点坐标里。调整截图边界时，笔迹仍贴在原来的内容上。

use std::sync::Arc;

use super::geometry::{self, Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Pen,
    Highlighter,
    Mosaic,
    /// 文字：点一下出输入框，回车 / 点别处落字；落下的文字可以拖动。
    Text,
}

pub const COLORS: [(u32, &str, &str); 8] = [
    (0xff453a, "红色", "Red"),
    (0xff9f0a, "橙色", "Orange"),
    (0xffd60a, "黄色", "Yellow"),
    (0x30d158, "绿色", "Green"),
    (0x0a84ff, "蓝色", "Blue"),
    (0xbf5af2, "紫色", "Purple"),
    (0xffffff, "白色", "White"),
    (0x1c1c1e, "黑色", "Black"),
];

pub const WIDTHS: [f64; 4] = [2., 4., 7., 12.];
pub const BLOCK_SIZES: [f64; 4] = [8., 14., 22., 36.];
/// 文字字号（pt），和笔宽共用同一个档位（`Editor::width`）。
pub const TEXT_SIZES: [f64; 4] = [14., 20., 28., 40.];

#[derive(Clone)]
pub struct Mark {
    tool: Tool,
    color: u32,
    size: f64,
    start: Point,
    end: Point,
    points: Vec<Point>,
    /// 文字标注的内容，`start` 是左上角、`end` 是右下角（按落字时量出的大小）。
    text: Option<Arc<str>>,
    /// 拖动文字时新位置的标注顶替旧的：旧的不再画，撤销拖动就是把新的拿掉。
    replaces: Option<Arc<Mark>>,
}

impl Mark {
    fn freehand(&self) -> bool {
        matches!(self.tool, Tool::Pen | Tool::Highlighter)
    }

    fn update(&mut self, point: Point, constrained: bool, bounds: Rect) {
        if self.freehand() {
            if self.points.last().copied() != Some(point) {
                self.points.push(point);
            }
            self.end = point;
        } else if constrained {
            let dx = point.x - self.start.x;
            let dy = point.y - self.start.y;
            let (dx, dy) = match self.tool {
                Tool::Rectangle | Tool::Ellipse | Tool::Mosaic => {
                    let available = |v: f64, from: f64, low: f64, high: f64| {
                        if v < 0. { from - low } else { high - from }
                    };
                    let side = dx
                        .abs()
                        .max(dy.abs())
                        .min(available(dx, self.start.x, bounds.x, bounds.right()))
                        .min(available(dy, self.start.y, bounds.y, bounds.bottom()));
                    (side.copysign(dx), side.copysign(dy))
                }
                _ => {
                    let step = std::f64::consts::FRAC_PI_4;
                    let angle = (dy.atan2(dx) / step).round() * step;
                    let length = dx.hypot(dy);
                    (length * angle.cos(), length * angle.sin())
                }
            };
            self.end = Point::new(self.start.x + dx, self.start.y + dy);
        } else {
            self.end = point;
        }
    }

    fn visible(&self) -> bool {
        match self.tool {
            Tool::Pen | Tool::Highlighter | Tool::Text => true,
            Tool::Line | Tool::Arrow => self.start != self.end,
            _ => {
                let rect = geometry::normalize(self.start, self.end);
                rect.w >= 1. && rect.h >= 1.
            }
        }
    }

    pub fn drawing(&self) -> Option<Drawing<'_>> {
        if !self.visible() {
            return None;
        }
        let rect = geometry::normalize(self.start, self.end);
        if let Some(text) = &self.text {
            return Some(Drawing::Text {
                at: self.start,
                text,
                color: self.color,
                size: self.size,
            });
        }
        let shape = match self.tool {
            Tool::Rectangle => Shape::Rectangle(rect),
            Tool::Ellipse => Shape::Ellipse(rect),
            Tool::Line => Shape::Line([self.start, self.end]),
            Tool::Arrow => {
                let dx = self.end.x - self.start.x;
                let dy = self.end.y - self.start.y;
                let length = dx.hypot(dy);
                let head = (self.size * 3. + 7.).min(length * 0.7);
                let x = self.end.x - dx / length * head;
                let y = self.end.y - dy / length * head;
                let (ox, oy) = (dy / length * head * 0.45, -dx / length * head * 0.45);
                Shape::Arrow {
                    shaft: [self.start, Point::new(x, y)],
                    head: [
                        self.end,
                        Point::new(x + ox, y + oy),
                        Point::new(x - ox, y - oy),
                    ],
                }
            }
            Tool::Pen | Tool::Highlighter => Shape::Freehand(&self.points),
            Tool::Mosaic => return Some(Drawing::Mosaic(rect, self.size)),
            // 文字标注一定带内容（见 `Editor::add_text`），在上面就返回了。
            Tool::Text => return None,
        };
        let (width, opacity) = if self.tool == Tool::Highlighter {
            (self.size * 4., 0.36)
        } else {
            (self.size, 1.)
        };
        Some(Drawing::Ink(shape, self.color, width, opacity))
    }
}

pub enum Shape<'a> {
    Rectangle(Rect),
    Ellipse(Rect),
    Line([Point; 2]),
    Arrow { shaft: [Point; 2], head: [Point; 3] },
    Freehand(&'a [Point]),
}

pub enum Drawing<'a> {
    Ink(Shape<'a>, u32, f64, f64),
    Mosaic(Rect, f64),
    /// `at` 是文字左上角（屏幕点坐标），`size` 是字号（pt）。
    Text {
        at: Point,
        text: &'a str,
        color: u32,
        size: f64,
    },
}

#[derive(Default)]
pub struct Editor {
    pub tool: Option<Tool>,
    pub color: Option<u32>,
    pub width: usize,
    pub block_size: usize,
    done: Vec<Arc<Mark>>,
    undone: Vec<Arc<Mark>>,
    draft: Option<Mark>,
    /// 拖动文字时，按下的点相对文字左上角的偏移。
    grab: Point,
}

impl Editor {
    pub fn clear(&mut self) {
        self.tool = None;
        self.done.clear();
        self.undone.clear();
        self.draft = None;
    }

    pub fn color(&self) -> u32 {
        self.color
            .unwrap_or(if self.tool == Some(Tool::Highlighter) {
                COLORS[2].0
            } else {
                COLORS[0].0
            })
    }

    pub fn begin(&mut self, tool: Tool, point: Point) {
        self.draft = Some(Mark {
            tool,
            color: self.color(),
            size: match tool {
                Tool::Mosaic => BLOCK_SIZES[self.block_size],
                Tool::Text => self.text_size(),
                _ => WIDTHS[self.width],
            },
            start: point,
            end: point,
            points: vec![point],
            text: None,
            replaces: None,
        });
    }

    pub fn drag(&mut self, point: Point, constrained: bool, bounds: Rect) {
        let grab = self.grab;
        if let Some(mark) = &mut self.draft {
            if mark.text.is_some() {
                // 拖文字：左上角跟着鼠标走（保持按下时的相对位置），按下的点不出选区。
                let point = geometry::clamp_point(point, bounds);
                let (w, h) = (mark.end.x - mark.start.x, mark.end.y - mark.start.y);
                mark.start = Point::new(point.x - grab.x, point.y - grab.y);
                mark.end = Point::new(mark.start.x + w, mark.start.y + h);
                return;
            }
            mark.update(geometry::clamp_point(point, bounds), constrained, bounds);
        }
    }

    /// 当前档位的文字字号（pt）。
    pub fn text_size(&self) -> f64 {
        TEXT_SIZES[self.width.min(TEXT_SIZES.len() - 1)]
    }

    /// 在 `at`（左上角）落一段文字，`extent` 是量出来的宽高（pt），用来点中、拖动。
    /// 空白文字不落，返回 false。
    pub fn add_text(&mut self, at: Point, text: &str, size: f64, extent: (f64, f64)) -> bool {
        let text = text.trim_end();
        if text.trim().is_empty() {
            return false;
        }
        self.done.push(Arc::new(Mark {
            tool: Tool::Text,
            color: self.color(),
            size,
            start: at,
            end: Point::new(at.x + extent.0, at.y + extent.1),
            points: Vec::new(),
            text: Some(text.into()),
            replaces: None,
        }));
        self.undone.clear();
        true
    }

    /// `point` 落在哪段文字上（最上面的那段），没有就是 None。
    pub fn text_at(&self, point: Point) -> Option<Arc<Mark>> {
        self.marks()
            .into_iter()
            .rev()
            .find(|mark| mark.text.is_some() && geometry::normalize(mark.start, mark.end).contains(point))
    }

    /// 开始拖动 `mark`（来自 [`Self::text_at`]），`point` 是按下的位置。
    pub fn begin_move(&mut self, mark: Arc<Mark>, point: Point) {
        self.grab = Point::new(point.x - mark.start.x, point.y - mark.start.y);
        let mut moved = Mark::clone(&mark);
        moved.replaces = Some(mark);
        self.draft = Some(moved);
    }

    pub fn drawing(&self) -> bool {
        self.draft.is_some()
    }

    pub fn finish(&mut self) {
        let Some(mark) = self.draft.take().filter(Mark::visible) else {
            return;
        };
        // 文字按下又原地松开：没动，不记一步撤销。
        if mark
            .replaces
            .as_ref()
            .is_some_and(|old| old.start == mark.start)
        {
            return;
        }
        self.done.push(Arc::new(mark));
        self.undone.clear();
    }

    pub fn cancel(&mut self) -> bool {
        self.draft.take().is_some()
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn undo(&mut self) {
        if !self.cancel()
            && let Some(mark) = self.done.pop()
        {
            self.undone.push(mark);
        }
    }

    pub fn redo(&mut self) {
        if !self.drawing()
            && let Some(mark) = self.undone.pop()
        {
            self.done.push(mark);
        }
    }

    /// 要画的标注：被拖到新位置的文字只画新位置那份。
    pub fn marks(&self) -> Vec<Arc<Mark>> {
        visible(self.done.clone())
    }

    pub fn preview(&self) -> Vec<Arc<Mark>> {
        let mut marks = self.done.clone();
        marks.extend(self.draft.clone().map(Arc::new));
        visible(marks)
    }
}

/// 去掉被后面的标注顶替掉的（拖动过的文字的旧位置）。
fn visible(marks: Vec<Arc<Mark>>) -> Vec<Arc<Mark>> {
    let replaced: Vec<*const Mark> = marks
        .iter()
        .filter_map(|mark| mark.replaces.as_ref().map(Arc::as_ptr))
        .collect();
    marks
        .into_iter()
        .filter(|mark| !replaced.contains(&Arc::as_ptr(mark)))
        .collect()
}

impl Mark {
    /// 文字标注的内容和左上角（自检、测试用）。
    pub fn text(&self) -> Option<(&str, Point)> {
        self.text.as_deref().map(|text| (text, self.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_with_text(at: Point) -> Editor {
        let mut editor = Editor {
            tool: Some(Tool::Text),
            ..Editor::default()
        };
        assert!(editor.add_text(at, "你好 Hi", 20., (80., 24.)));
        editor
    }

    #[test]
    fn blank_text_is_not_placed() {
        // 打开输入框什么都没打就点走：不能留下一个看不见、却点得中的空标注。
        let mut editor = Editor::default();
        assert!(!editor.add_text(Point::new(0., 0.), "  ", 20., (10., 24.)));
        assert!(!editor.can_undo());
    }

    #[test]
    fn text_is_hit_inside_its_measured_box_only() {
        let editor = editor_with_text(Point::new(100., 50.));
        assert!(editor.text_at(Point::new(120., 60.)).is_some());
        assert!(editor.text_at(Point::new(181., 60.)).is_none());
        assert!(editor.text_at(Point::new(120., 75.)).is_none());
    }

    #[test]
    fn moving_text_keeps_the_grab_offset_and_undo_puts_it_back() {
        // 拖动是一步可撤销的操作：撤销后字回到原处，而且只画一份（旧位置不会和新位置同时出现）。
        let mut editor = editor_with_text(Point::new(100., 50.));
        let bounds = Rect::new(0., 0., 400., 300.);
        let mark = editor.text_at(Point::new(110., 55.)).unwrap();
        editor.begin_move(mark, Point::new(110., 55.));
        editor.drag(Point::new(210., 155.), false, bounds);
        editor.finish();
        let texts = |editor: &Editor| -> Vec<Point> {
            editor
                .marks()
                .iter()
                .filter_map(|mark| mark.text().map(|(_, at)| at))
                .collect()
        };
        assert_eq!(texts(&editor), [Point::new(200., 150.)]);
        assert!(editor.text_at(Point::new(205., 155.)).is_some());
        editor.undo();
        assert_eq!(texts(&editor), [Point::new(100., 50.)]);
        editor.redo();
        assert_eq!(texts(&editor), [Point::new(200., 150.)]);
    }

    #[test]
    fn clicking_text_without_moving_adds_no_undo_step() {
        let mut editor = editor_with_text(Point::new(100., 50.));
        let mark = editor.text_at(Point::new(110., 55.)).unwrap();
        editor.begin_move(mark, Point::new(110., 55.));
        editor.finish();
        editor.undo();
        // 唯一的一步撤销就是落字本身。
        assert!(editor.marks().is_empty());
    }

    #[test]
    fn text_uses_the_current_color_and_size_step() {
        let mut editor = Editor {
            color: Some(COLORS[4].0),
            width: 3,
            ..Editor::default()
        };
        assert_eq!(editor.text_size(), TEXT_SIZES[3]);
        editor.add_text(Point::new(0., 0.), "x", editor.text_size(), (10., 48.));
        let marks = editor.marks();
        let Some(Drawing::Text { color, size, .. }) = marks.first().and_then(|m| m.drawing()) else {
            panic!("not text");
        };
        assert_eq!((color, size), (COLORS[4].0, TEXT_SIZES[3]));
    }
}
