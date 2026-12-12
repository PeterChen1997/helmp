//! 截图遮罩上鼠标指针的形状：选区状态 + 鼠标位置 + 标注工具 → 用哪种指针。纯函数，原生设置见 `native::set_pointer`。
//!
//! 和 macOS 自带截图、Snipaste、CleanShot 一致：选区里面是四向移动，上下边上下箭头、左右边左右箭头，
//! 四个角对角线箭头，选区外面（和还没框选时）是十字准星。标注工具激活时按工具来。

use super::annotation::Tool;
use super::geometry::{Handle, Hit, Point};
use super::selector::{EditKind, GRAB, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// 框选 / 重新框选，画笔这类标注工具。
    Crosshair,
    /// 整体拖动选区（四向箭头）。
    Move,
    /// 上下边：上下双向箭头。
    ResizeUpDown,
    /// 左右边：左右双向箭头。
    ResizeLeftRight,
    /// 左上 / 右下角。
    ResizeNorthWestSouthEast,
    /// 右上 / 左下角。
    ResizeNorthEastSouthWest,
    /// 文字工具：空白处点一下开始打字。
    IBeam,
    /// 文字工具：停在已落下的字上（可以拖）。
    OpenHand,
    /// 文字工具：正在拖一段字。
    ClosedHand,
}

/// 遮罩上此刻该用的指针。
///
/// - `state` / `mouse`：这块屏的选区状态和鼠标位置（本屏坐标）。
/// - `tool`：选好区域后激活的标注工具（没选区时不看）。
/// - `on_text`：文字工具下鼠标停在已落下的字上；`dragging_text`：正在拖它。
pub fn pick(
    state: &State,
    mouse: Point,
    tool: Option<Tool>,
    on_text: bool,
    dragging_text: bool,
) -> Pointer {
    let (rect, edit) = match *state {
        // 还没选、正在框选：十字准星。
        State::Idle { .. } | State::Dragging { .. } => return Pointer::Crosshair,
        State::Selected { rect, edit } => (rect, edit),
    };
    // 标注工具激活：按工具来，选区的移动 / 缩放不响应（点下去是画，不是拖选区）。
    match tool {
        Some(Tool::Text) if on_text && dragging_text => return Pointer::ClosedHand,
        Some(Tool::Text) if on_text => return Pointer::OpenHand,
        Some(Tool::Text) => return Pointer::IBeam,
        Some(_) => return Pointer::Crosshair,
        None => {}
    }
    // 正在拖：指针跟着这次操作走，鼠标甩出边框的容差范围也不变（不然拉伸时会闪回十字准星）。
    let hit = match edit {
        Some(edit) => match edit.kind {
            EditKind::Move => Hit::Inside,
            EditKind::Resize(handle) => Hit::Handle(handle),
        },
        None => super::geometry::hit_test(rect, mouse, GRAB),
    };
    match hit {
        Hit::Handle(Handle::TopLeft | Handle::BottomRight) => Pointer::ResizeNorthWestSouthEast,
        Hit::Handle(Handle::TopRight | Handle::BottomLeft) => Pointer::ResizeNorthEastSouthWest,
        Hit::Handle(Handle::Top | Handle::Bottom) => Pointer::ResizeUpDown,
        Hit::Handle(Handle::Left | Handle::Right) => Pointer::ResizeLeftRight,
        Hit::Inside => Pointer::Move,
        Hit::Outside => Pointer::Crosshair,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::geometry::Rect;
    use crate::capture::selector::{Edit, Selector};

    /// 选区 (100,100)–(300,200)。
    const SEL: Rect = Rect::new(100.0, 100.0, 200.0, 100.0);

    fn selected() -> State {
        State::Selected {
            rect: SEL,
            edit: None,
        }
    }

    fn at(x: f64, y: f64) -> Pointer {
        pick(&selected(), Point::new(x, y), None, false, false)
    }

    #[test]
    fn each_part_of_the_selection_shows_what_dragging_there_does() {
        // 指针是唯一的提示：用户靠它知道按下去拖会移动选区、拉哪条边、还是重新框选。
        // 指针和实际行为对不上，就会在想挪选区时把它拉变形、想拉边时重新框选。
        assert_eq!(at(200.0, 150.0), Pointer::Move, "里面：整体拖动");
        assert_eq!(at(200.0, 100.0), Pointer::ResizeUpDown, "上边");
        assert_eq!(at(200.0, 200.0), Pointer::ResizeUpDown, "下边");
        assert_eq!(at(100.0, 150.0), Pointer::ResizeLeftRight, "左边");
        assert_eq!(at(300.0, 150.0), Pointer::ResizeLeftRight, "右边");
        assert_eq!(
            at(100.0, 100.0),
            Pointer::ResizeNorthWestSouthEast,
            "左上角"
        );
        assert_eq!(
            at(300.0, 200.0),
            Pointer::ResizeNorthWestSouthEast,
            "右下角"
        );
        assert_eq!(
            at(300.0, 100.0),
            Pointer::ResizeNorthEastSouthWest,
            "右上角"
        );
        assert_eq!(
            at(100.0, 200.0),
            Pointer::ResizeNorthEastSouthWest,
            "左下角"
        );
        assert_eq!(at(500.0, 400.0), Pointer::Crosshair, "外面：重新框选");
    }

    #[test]
    fn edges_have_the_same_tolerance_as_grabbing_them() {
        // 边框只有 1 pt：指针的感应范围必须和按下去能抓到边的范围（GRAB）完全一致，
        // 否则会出现「指针是箭头、按下去却在重新框选」或反过来的错位。
        assert_eq!(
            at(200.0, 100.0 - GRAB),
            Pointer::ResizeUpDown,
            "外侧容差内仍是边"
        );
        assert_eq!(
            at(200.0, 100.0 + GRAB),
            Pointer::ResizeUpDown,
            "内侧容差内仍是边"
        );
        assert_eq!(
            at(200.0, 100.0 - GRAB - 1.0),
            Pointer::Crosshair,
            "容差外就是外面"
        );
        assert_eq!(
            at(200.0, 100.0 + GRAB + 1.0),
            Pointer::Move,
            "容差外就是里面"
        );
        assert_eq!(
            at(100.0 - GRAB, 100.0 - GRAB),
            Pointer::ResizeNorthWestSouthEast
        );
    }

    #[test]
    fn the_pointer_predicts_what_pressing_there_does() {
        // 指针说什么，按下去就得做什么：在各处按下后，拖动中的指针必须和按下前一样
        // （按下前是左右箭头，按下后就该在拉左右边；按下前是十字准星，按下后就该在重新框选）。
        let bounds = Rect::new(0.0, 0.0, 1000.0, 800.0);
        for (x, y) in [
            (200.0, 150.0),
            (200.0, 95.0),
            (95.0, 150.0),
            (305.0, 205.0),
            (296.0, 104.0),
            (50.0, 50.0),
            (200.0, 210.0),
        ] {
            let p = Point::new(x, y);
            let before = at(x, y);
            let mut selector = Selector {
                state: selected(),
                bounds,
            };
            selector.press(p, 1, &[]);
            let during = pick(
                &selector.state,
                Point::new(x + 40.0, y + 40.0),
                None,
                false,
                false,
            );
            assert_eq!(during, before, "在 ({x}, {y}) 按下后：{:?}", selector.state);
        }
    }

    #[test]
    fn before_a_selection_exists_it_is_always_a_crosshair() {
        // 进入截图、还没框选（含悬停在窗口上、正在拖出选区）时，任何位置按下都是框选。
        let idle = State::Idle { hover: Some(SEL) };
        assert_eq!(
            pick(&idle, Point::new(200.0, 150.0), None, false, false),
            Pointer::Crosshair
        );
        let dragging = State::Dragging {
            anchor: Point::new(0.0, 0.0),
            current: Point::new(200.0, 150.0),
            hover: None,
        };
        assert_eq!(
            pick(&dragging, Point::new(200.0, 150.0), None, false, false),
            Pointer::Crosshair
        );
    }

    #[test]
    fn while_dragging_the_pointer_follows_the_drag_not_the_mouse() {
        // 拉右边时鼠标往往甩出边框的容差范围；指针要一直是左右箭头，直到松手，否则拖动中会闪成十字准星。
        let resizing = State::Selected {
            rect: SEL,
            edit: Some(Edit {
                kind: EditKind::Resize(Handle::Right),
                start: SEL,
                from: Point::new(300.0, 150.0),
            }),
        };
        assert_eq!(
            pick(&resizing, Point::new(600.0, 10.0), None, false, false),
            Pointer::ResizeLeftRight
        );
        let moving = State::Selected {
            rect: SEL,
            edit: Some(Edit {
                kind: EditKind::Move,
                start: SEL,
                from: Point::new(200.0, 150.0),
            }),
        };
        assert_eq!(
            pick(&moving, Point::new(100.0, 100.0), None, false, false),
            Pointer::Move
        );
    }

    #[test]
    fn an_active_annotation_tool_overrides_move_and_resize() {
        // 选了画笔 / 文字工具后，在选区里按下是画、是打字，不是拖选区：指针必须是工具的，
        // 不能还显示移动 / 缩放箭头，让用户以为会把选区拖走。
        let s = selected();
        for (x, y) in [
            (200.0, 150.0),
            (200.0, 100.0),
            (100.0, 100.0),
            (500.0, 400.0),
        ] {
            let p = Point::new(x, y);
            assert_eq!(
                pick(&s, p, Some(Tool::Rectangle), false, false),
                Pointer::Crosshair
            );
            assert_eq!(pick(&s, p, Some(Tool::Text), false, false), Pointer::IBeam);
        }
        let inside = Point::new(200.0, 150.0);
        assert_eq!(
            pick(&s, inside, Some(Tool::Text), true, false),
            Pointer::OpenHand,
            "停在字上：可以拖"
        );
        assert_eq!(
            pick(&s, inside, Some(Tool::Text), true, true),
            Pointer::ClosedHand,
            "正在拖字"
        );
    }
}
