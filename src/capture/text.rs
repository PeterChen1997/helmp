//! 文字标注的字体、量尺寸和导出时的绘制。预览（GPUI）和导出（AppKit）用同一款系统字体、同样的字重和行高，
//! 落字时在这里量出宽高，点中、拖动都按这个框算。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing as _, NSColor, NSFont, NSFontWeightSemibold,
    NSGraphicsContext,
};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSAttributedString, NSAttributedStringKey, NSDictionary, NSString};

use super::geometry::Point;

/// 文字的字重：截图上的字要压得住底图，用半粗。预览里对应 `FontWeight::SEMIBOLD`。
fn font(size: f64) -> Retained<NSFont> {
    // SAFETY: 权重常量来自 AppKit。
    NSFont::systemFontOfSize_weight(size, unsafe { NSFontWeightSemibold })
}

/// 一行字的行高（pt）：系统字体的 ascender − descender + leading，导出时 AppKit 也按它排。
pub fn line_height(size: f64) -> f64 {
    let font = font(size);
    (font.ascender() - font.descender() + font.leading()).ceil()
}

fn attributed(text: &str, size: f64, color: u32) -> Retained<NSAttributedString> {
    let channel = |shift: u32| f64::from((color >> shift) & 255) / 255.;
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.);
    let font = font(size);
    // SAFETY: AppKit 导出的属性键常量，值的类型与键匹配（NSFont / NSColor）。
    let keys: [&NSAttributedStringKey; 2] = unsafe {
        [
            objc2_app_kit::NSFontAttributeName,
            objc2_app_kit::NSForegroundColorAttributeName,
        ]
    };
    let objects: [&AnyObject; 2] = [&font, &color];
    let attributes = NSDictionary::from_slices(&keys, &objects);
    // SAFETY: 属性字典里只有上面两个合法的键值。
    unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(text), &attributes) }
}

/// 文字排出来的宽高（pt）。
pub fn measure(text: &str, size: f64) -> (f64, f64) {
    let extent = attributed(text, size, 0).size();
    (extent.width.ceil(), extent.height.ceil().max(line_height(size)))
}

/// 在 `ctx` 里以 `at` 为左上角画一段字。`ctx` 的坐标此时必须是 y 向下的屏幕点坐标（见 composite）。
pub fn draw(ctx: &CGContext, at: Point, text: &str, size: f64, color: u32) {
    let string = attributed(text, size, color);
    let graphics = NSGraphicsContext::graphicsContextWithCGContext_flipped(ctx, true);
    // 当前图形上下文是每个线程各自的：合成在后台线程里，先存下原来的，画完还回去。
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&graphics));
    string.drawAtPoint(CGPoint::new(at.x, at.y));
    NSGraphicsContext::setCurrentContext(previous.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longer_text_and_bigger_size_measure_bigger() {
        // 点中、拖动按量出来的框算：字多了、字号大了，框必须跟着变大，不然点不中刚落下的字。
        let (short, _) = measure("Hi", 20.);
        let (long, h) = measure("Hi there 你好", 20.);
        assert!(long > short, "{short} {long}");
        assert!(h >= line_height(20.));
        let (_, big) = measure("Hi", 40.);
        assert!(big > h, "{h} {big}");
    }
}
