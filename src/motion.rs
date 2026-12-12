//! 动效的统一入口：时长、缓动、弹簧参数，以及「减少动态效果」的开关。
//!
//! 各窗口以前各写各的时长（面板 120 ms、便签 160 ms），系统的「减少动态效果」也只有面板改高度认。
//! 现在都从这里取：新加的过渡先问 [`enabled`]，关掉时直接落到终点——状态照样要变，只是不演过程。
//! 设计依据见 `design/motion-review/README.md`。

use std::time::Duration;

use gpui_kit::{SpringConfig, SpringState};

/// 小范围的变化：面板改高度、提示淡出。
pub const FAST: Duration = Duration::from_millis(120);
/// 容器变形：面板进出范围时宽高一起变、便签耳标 ↔ 卡片。
pub const BASE: Duration = Duration::from_millis(180);
/// 手动逐帧改窗口 frame 时的步长（约 120 帧 / 秒）。
pub const FRAME: Duration = Duration::from_millis(8);

/// 选中底板跟随选中项的弹簧（刚度、阻尼、质量）。接近临界阻尼，不回弹；
/// 移动一行约 0.1 秒走完一半、0.2 秒基本到位，连按时保留速度接着走。
pub const SELECTION_SPRING: SpringConfig = SpringConfig::new(260., 30., 0.85);
/// 离目标不到这么多（点）就算到位。
const SELECTION_EPSILON: f32 = 0.25;
/// 单步最长按这么久算：窗口被挡住、掉帧之后不会一步跨到终点。
const MAX_STEP: f32 = 0.064;

/// 选中底板朝 `target` 走 `dt` 秒。返回新的位置 / 速度，以及是否已经到位（到位后不用再请求下一帧）。
/// `state` 为 `None`（底板刚出现）或 `animated = false`（减少动态效果）时直接落在目标上。
pub fn step_selection(
    state: Option<SpringState>,
    target: f32,
    dt: f32,
    animated: bool,
) -> (SpringState, bool) {
    let landed = SpringState {
        position: target,
        velocity: 0.,
    };
    let Some(state) = state.filter(|_| animated) else {
        return (landed, true);
    };
    let next = SELECTION_SPRING.step(state, target, dt.clamp(0., MAX_STEP));
    if SELECTION_SPRING.is_settled(next, target, SELECTION_EPSILON) {
        (landed, true)
    } else {
        (next, false)
    }
}

/// 系统设置里有没有开「减少动态效果」。`HELMP_REDUCE_MOTION=1 / 0` 可以强制（自检、截图用）。
pub fn enabled() -> bool {
    match std::env::var("HELMP_REDUCE_MOTION").as_deref() {
        Ok("1") => false,
        Ok("0") => true,
        _ => !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
    }
}

/// 缓动：ease-out（三次方），`t` 截到 0..=1。
pub fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 一段过渡走到哪了：返回缓动后的进度，`None` 表示已经结束，调用方把终点原样设上去
/// （不靠插值「凑」到终点，避免差半个像素）。`animated = false`（减少动态效果）时一开始就结束。
pub fn progress(elapsed: Duration, duration: Duration, animated: bool) -> Option<f64> {
    if !animated || duration.is_zero() {
        return None;
    }
    let t = elapsed.as_secs_f64() / duration.as_secs_f64();
    (t < 1.0).then(|| ease_out(t))
}

/// 延后一小段再开始的淡入：`t` 是整段动画的线性进度，前 `delay` 这一段保持 0。
/// 容器先动、里面的内容晚一点跟上，两者不抢同一拍。
pub fn delayed(t: f32, delay: f32) -> f32 {
    if delay >= 1.0 {
        return if t >= 1.0 { 1.0 } else { 0.0 };
    }
    ((t - delay) / (1.0 - delay)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_motion_lands_on_the_end_state_instead_of_skipping_the_change() {
        // 「减少动态效果」只是不演过程：过渡一开始就算结束，调用方照样把终点设上去。
        // 要是这里返回某个中间进度，面板就会停在半路的尺寸上。
        assert_eq!(progress(Duration::ZERO, BASE, false), None);
        assert_eq!(progress(Duration::from_millis(50), BASE, false), None);
        // 开着动效时，时间到了也交回 None，由调用方设精确的终点。
        assert_eq!(progress(BASE, BASE, true), None);
        assert!(progress(Duration::from_millis(90), BASE, true).is_some());
    }

    #[test]
    fn ease_out_starts_fast_and_never_overshoots() {
        // 面板长高要「先快后慢」地停在终点：过冲的话窗口会比内容高一截再缩回来。
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
        let mut last = 0.0;
        for step in 0..=20 {
            let value = ease_out(f64::from(step) / 20.0);
            assert!(value >= last && value <= 1.0);
            last = value;
        }
        // 传进来的 t 越界（定时器晚到）也不能越过终点。
        assert_eq!(ease_out(1.7), 1.0);
    }

    #[test]
    fn the_selection_plate_glides_to_the_new_row_and_keeps_its_speed_when_retargeted() {
        let at = |position| Some(SpringState { position, velocity: 0. });
        // 底板刚出现（唤起、列表换了一批）或开了减少动态效果：直接在目标上，不从别处滑过来。
        assert_eq!(step_selection(None, 80., 0.016, true).0.position, 80.);
        assert!(step_selection(None, 80., 0.016, true).1);
        assert_eq!(step_selection(at(0.), 80., 0.016, false), (SpringState { position: 80., velocity: 0. }, true));
        // 按一下 ↓（目标下移 40）：一帧之后在路上，没到也没越过；不回弹（全程不超过目标）。
        let (mut state, mut settled) = step_selection(at(0.), 40., 0.008, true);
        assert!(!settled && state.position > 0. && state.position < 40.);
        let mut frames = 1;
        while !settled {
            (state, settled) = step_selection(Some(state), 40., 0.008, true);
            assert!(state.position <= 40.25, "越过了目标：{}", state.position);
            frames += 1;
            assert!(frames < 120, "一秒还没到位，按键跟不上手");
        }
        assert_eq!(state, SpringState { position: 40., velocity: 0. });
        // 连按：还在路上就换了目标，速度接着用，不是停下来重新起步。
        let (moving, _) = step_selection(at(0.), 40., 0.05, true);
        assert!(moving.velocity > 0.);
        let (retargeted, _) = step_selection(Some(moving), 80., 0.008, true);
        assert!(retargeted.position > moving.position && retargeted.velocity > 0.);
        // 掉帧（隔了很久才画下一帧）也不会一步跨到终点。
        let (late, settled) = step_selection(at(0.), 400., 5.0, true);
        assert!(!settled && late.position < 400.);
    }

    #[test]
    fn delayed_content_waits_for_the_container_then_catches_up() {
        // 进入范围时内容比容器晚一拍淡入：延后段里必须完全不可见，结束时必须完全不透明。
        assert_eq!(delayed(0.0, 0.25), 0.0);
        assert_eq!(delayed(0.2, 0.25), 0.0);
        assert!(delayed(0.6, 0.25) > 0.0 && delayed(0.6, 0.25) < 1.0);
        assert_eq!(delayed(1.0, 0.25), 1.0);
    }
}
