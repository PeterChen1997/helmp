//! 截图界面（冻结屏幕 → 框选 → 保存 / 复制 / 钉图 / 识别文字）的端到端测试。
//!
//! 命令行部分不开窗口：检查三个截图命令都打开截图界面、模式对。
//! 图形部分用图形自检（屏幕外、不抢焦点）真的打开遮罩：`HELMP_CAPTURE_FIXTURE` 用一张夹具图代替真实截屏
//! （不需要录屏权限，也不会截到用户的屏幕），`drag:` / `click:` / 按键模拟用户操作，
//! 再看存出来的文件和识别结果。和其他图形测试一样标了 `#[ignore]`（菜单栏会短暂出现图标），
//! 手动运行：`cargo test --release --test e2e_capture -- --ignored`。

mod support;

use support::{Helmp, repo_file};

/// 夹具：1200×320 像素，「你好 Huan 2026」+ 一行英文。按 2 倍屏用 = 600×160 点。
fn fixture() -> String {
    repo_file("tests/fixtures/ocr-zh-en.png")
        .display()
        .to_string()
}

fn png_size(path: &std::path::Path) -> (u32, u32) {
    let bytes = std::fs::read(path).expect("read png");
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "不是 PNG：{}",
        path.display()
    );
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (word(16), word(20))
}

#[test]
fn capture_commands_open_the_overlay_in_the_right_mode() {
    // 三个命令都改成冻结屏幕后框选；回车的默认动作各自保留旧命令的含义。
    // 旧 id（screenshot:clipboard / screenshot:save）不能变：最近使用和快捷键都按 id 找它们。
    let h = Helmp::new().env("HELMP_CAPTURE_FIXTURE", fixture());
    assert_eq!(
        h.run("screenshot:clipboard", "截图", &[]).trim(),
        "open capture: copy"
    );
    assert_eq!(
        h.run("screenshot:save", "截图", &[]).trim(),
        "open capture: save"
    );
    assert_eq!(
        h.run("screenshot:ocr-screen", "截图", &[]).trim(),
        "open capture: ocr"
    );
    let row = h.find("screenshot", |r| r.id == "screenshot:clipboard");
    assert_eq!(row.title, "Screenshot");
    // 旧名字也还能搜到。
    let zh = Helmp::new().lang("zh_hans");
    assert_eq!(
        zh.find("截图到剪贴板", |r| r.id == "screenshot:clipboard")
            .title,
        "截图"
    );
}

/// 图形自检的输出里以 `prefix` 开头的那一行。
fn line<'a>(out: &'a str, prefix: &str) -> &'a str {
    out.lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("没有 {prefix:?}：\n{out}"))
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_screenshot_and_ocr_are_two_separate_registered_shortcuts() {
    // 「截图」⇧⌘1 和「截图识别文字」⇧⌘2 是两条独立的全局快捷键：默认两条都真的注册上。
    let h = Helmp::new()
        .env("HELMP_NO_WELCOME", "1")
        .env("HELMP_SELF_TEST", "1");
    let out = gui(&h);
    let hotkeys = line(&out, "self-test hotkeys:");
    for expected in [" screenshot-capture=⇧⌘1 ", " screenshot=⇧⌘2 "] {
        assert!(hotkeys.contains(expected), "缺少 {expected:?}：{hotkeys}");
    }

    // 手改配置让「截图识别文字」也用 ⇧⌘1：不能悄悄覆盖掉「截图」，要把冲突记下来（设置里显示「未生效」）。
    let h = Helmp::new()
        .config(|c| c["extensions"] = serde_json::json!({"screenshot": {"hotkey": "cmd-shift-1"}}))
        .env("HELMP_NO_WELCOME", "1")
        .env("HELMP_SELF_TEST", "1");
    let out = gui(&h);
    let hotkeys = line(&out, "self-test hotkeys:");
    assert!(hotkeys.contains(" screenshot-capture=⇧⌘1 "), "{hotkeys}");
    assert!(hotkeys.contains(" screenshot=-(Duplicate"), "{hotkeys}");
}

/// 跑一次图形自检，要求正常退出，返回 stdout。
fn gui(h: &Helmp) -> String {
    let out = h.output(&[]);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "图形自检失败（{}）\nstdout:\n{stdout}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// 截图界面的图形自检环境：按 `hotkey`（`screenshot-capture` 截图、`screenshot` 截图识别文字）打开，
/// 再依次执行 `keys`。
fn capture_env(h: Helmp, hotkey: &str, keys: &str) -> Helmp {
    h.env("HELMP_NO_WELCOME", "1")
        .env("HELMP_SELF_TEST", "1")
        .env("HELMP_CAPTURE_FIXTURE", fixture())
        .env("HELMP_CAPTURE_FIXTURE_SCALE", "2")
        .env("HELMP_SELF_TEST_HOTKEY", hotkey)
        .env("HELMP_SELF_TEST_KEYS", keys)
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_select_then_save_writes_the_full_resolution_crop() {
    // 截图快捷键 → 冻结的画面（夹具，2 倍屏）→ 拖出 100×50 点的选区 → ⌘S：
    // 存出来的 PNG 必须是 200×100 像素（Retina 下按像素裁，不能按点缩小变糊），放在设置的目录里。
    let keys = "drag:10,10,110,60 cmd-s";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    );
    let out = gui(&h);
    let opened = line(&out, "self-test hotkey screenshot-capture:");
    assert!(opened.contains("overlays=1"), "快捷键应打开遮罩：{opened}");
    let dragged = line(&out, "self-test key drag:");
    assert!(
        dragged.contains("selection=Some((10.0, 10.0, 100.0, 50.0))"),
        "{dragged}"
    );
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("overlays=0"), "保存后遮罩应关闭：{saved}");
    assert!(saved.contains("toast Saved"), "保存后要有提示：{saved}");
    let files: Vec<_> = std::fs::read_dir(&shots)
        .unwrap_or_else(|err| panic!("{} 没有创建：{err}\n{out}", shots.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("Helmp Screenshot ") && name.ends_with(".png"),
        "{name}"
    );
    assert_eq!(png_size(&files[0]), (200, 100));
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_ocr_mode_recognizes_on_release_and_copies() {
    // 截图识别文字：松开鼠标立即识别（没有工具栏这一步），结果窗口里是夹具上的中英文，
    // 并且自动复制（演练模式下只记日志，不碰用户剪贴板）。
    let keys = "drag:0,0,600,160 wait:6";
    let h = capture_env(Helmp::new(), "screenshot", keys);
    let out = gui(&h);
    let opened = line(&out, "self-test hotkey screenshot:");
    assert!(opened.contains("overlays=1"), "{opened}");
    let done = line(&out, "self-test key wait:6");
    for expected in ["你好", "Huan", "2026", "quick brown fox", "copied=true"] {
        assert!(done.contains(expected), "识别结果缺少 {expected:?}：{done}");
    }
    assert!(done.contains("overlays=0"), "识别时遮罩应关闭：{done}");
    assert!(
        done.contains("[dry-run] copy text"),
        "演练模式不能写真实剪贴板：{done}"
    );
    assert!(done.contains("2 lines"), "标题要说出行数：{done}");
    // CARM-88：结果窗口必须是非激活面板。激活型窗口只有 Helmp 在前台时才收得到键，
    // 激活被系统拒绝或前台被别的 App 拿走时 Esc 会落进那个 App，结果窗口关不掉。
    assert!(
        done.contains("result_nonactivating=Some(true)"),
        "识别结果窗口要是非激活面板：{done}"
    );
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_pin_then_copy_and_close() {
    // 选区 (100,10)–(400,100)，工具栏从屏幕左边开始，「钉图」在 (539,125)（最左是关闭和「截图 | 录屏」切换）。
    // 钉住后 ⌘C 复制钉图（600×180 像素），Esc 关掉钉图；Esc 也能直接关掉截图界面。
    let keys = "drag:100,10,400,100 click:569,125 cmd-c escape";
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let pinned = line(&out, "self-test key click:569,125:");
    assert!(
        pinned.contains("overlays=0") && pinned.contains("pins=1"),
        "{pinned}"
    );
    let copied = line(&out, "self-test key cmd-c:");
    assert!(copied.contains("[dry-run] copy image 600x180"), "{copied}");
    assert!(copied.contains("toast Copied to Clipboard"), "{copied}");
    let closed = line(&out, "self-test key escape:");
    assert!(closed.contains("pins=0"), "{closed}");

    let keys = "escape";
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let cancelled = line(&out, "self-test key escape:");
    assert!(
        cancelled.contains("overlays=0") && cancelled.contains("\"cancel\""),
        "{cancelled}"
    );
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_annotations_are_baked_into_the_saved_retina_png() {
    let h = Helmp::new();
    let fixture = h.root.join("annotation-fixture.png");
    let source_value = |x, y| ((x + 2 * y) % 127) as u8;
    let mut encoder = png::Encoder::new(std::fs::File::create(&fixture).unwrap(), 1200, 320);
    encoder.set_color(png::ColorType::Rgb);
    let pixels: Vec<_> = (0..320)
        .flat_map(|y| (0..1200).flat_map(move |x| [source_value(x, y); 3]))
        .collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();

    // 选区 (12,6)–(550,110)，主工具栏下方只有一排的空间，选项排到主工具栏上面。
    let keys = concat!(
        "drag:12,6,550,110 click:203,135 click:318,92 drag:32,24,80,48 ",
        "click:457,92 cmd-a ~B2285C enter drag:90,24,130,48 ",
        "click:383,135 drag:150,24,198,54 cmd-z cmd-shift-z cmd-s"
    );
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({"save_dir": shots_for_config})),
        "screenshot-capture",
        keys,
    )
    .env("HELMP_CAPTURE_FIXTURE", fixture.display().to_string());
    let out = gui(&h);
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("toast Saved"), "{out}");
    let path = std::fs::read_dir(shots)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = std::fs::read(path).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).unwrap();
    assert_eq!((info.width, info.height), (1076, 208));
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let channels = info.color_type.samples();
    assert!(matches!(
        info.color_type,
        png::ColorType::Rgb | png::ColorType::Rgba
    ));
    let rgb = |x, y| {
        let offset = y * info.line_size + x * channels;
        <[u8; 3]>::try_from(&buffer[offset..offset + 3]).unwrap()
    };
    let near = |actual: [u8; 3], expected: [u8; 3]| {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 10),
            "{actual:?} differs from {expected:?}\n{out}"
        );
    };
    near(rgb(70, 36), [0x0a, 0x84, 0xff]); // 预设蓝色矩形
    near(rgb(185, 36), [0xb2, 0x28, 0x5c]); // HEX 自定义色矩形
    let tile = rgb(278, 38);
    assert_eq!(tile, rgb(287, 43), "同一块马赛克里的像素应相同");
    assert_ne!(tile, rgb(298, 38), "相邻色块应取到各自的颜色");
    near(rgb(274, 38), [source_value(274 + 24, 38 + 12); 3]); // 色块边外不受影响
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_rightmost_capture_button_copies() {
    let keys = "drag:12,6,550,110 click:598,135";
    let out = gui(&capture_env(Helmp::new(), "screenshot-capture", keys));
    let copied = line(&out, "self-test key click:598,135:");
    assert!(copied.contains("overlays=0"), "{out}");
    assert!(copied.contains("[dry-run] copy image 1076x208"), "{out}");
}

/// 截图历史目录里的元数据（`<id>.json`），按 id 从旧到新。
fn history(h: &Helmp) -> Vec<serde_json::Value> {
    let dir = h.data_file("capture-history");
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut entries: Vec<serde_json::Value> = read
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap())
        .collect();
    entries.sort_by_key(|entry| entry["id"].as_u64());
    entries
}

/// 往截图历史里放一张（夹具图，1200×320 像素 = 600×160 点），返回 id。
fn seed_history(h: &Helmp, id: u64, ended: &str) -> u64 {
    let dir = h.data_file("capture-history");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(fixture(), dir.join(format!("{id}.png"))).unwrap();
    let meta = serde_json::json!({
        "id": id, "width": 1200, "height": 320, "ended": ended,
        "rect": [40.0, 40.0, 600.0, 160.0],
        "screen": [0.0, 0.0, 1512.0, 982.0],
        "visible": [0.0, 37.0, 1512.0, 880.0],
    });
    std::fs::write(dir.join(format!("{id}.json")), meta.to_string()).unwrap();
    id
}

#[test]
fn screenshot_history_scope_lists_reopens_and_deletes() {
    // 「截图历史」命令范围：最新的在前；回车再钉到屏幕上（交给截图界面），⌘K「删除」真的删掉文件。
    let h = Helmp::new();
    let entry = h.find("screenshot history", |r| r.id == "screenshot:history");
    assert_eq!(entry.title, "Screenshot History");
    let scope = "screenshot:history";
    let empty = h.query_in(scope, "");
    assert_eq!(empty.len(), 1, "{empty:?}");
    assert_eq!(empty[0].title, "No screenshots yet");

    let old = seed_history(&h, 1_700_000_000_000, "copied");
    let new = seed_history(&h, 1_700_000_100_000, "recognized");
    let rows = h.query_in(scope, "");
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(
        ids,
        [format!("{scope}:{new}"), format!("{scope}:{old}")],
        "最新的在前：{rows:?}"
    );
    assert_eq!(rows[0].subtitle, "Text recognized · 1200 × 320 px");

    let id = format!("{scope}:{new}");
    assert_eq!(
        h.run_in(scope, &id, "", &[]).trim(),
        format!("open capture: history-pin {new}")
    );
    assert_eq!(
        h.run_in(scope, &id, "", &["--action", "Recognize Text"])
            .trim(),
        format!("open capture: history-recognize {new}")
    );
    // 复制在演练模式下只回报，不碰用户剪贴板。
    let copied = h.run_in(scope, &id, "", &["--action", "Copy"]);
    assert!(copied.contains("[dry-run]"), "{copied}");
    h.run_in(scope, &id, "", &["--action", "Delete"]);
    let dir = h.data_file("capture-history");
    assert!(!dir.join(format!("{new}.png")).exists());
    assert!(!dir.join(format!("{new}.json")).exists());
    assert_eq!(h.query_in(scope, "").len(), 1);

    // 设置里关掉了：说清楚，不列出旧的。
    let off = Helmp::new().config(|c| c["screenshot"] = serde_json::json!({"history": false}));
    seed_history(&off, 1, "copied");
    let rows = off.query_in(scope, "");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].title, "Screenshot history is off");
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_completed_captures_are_kept_in_history() {
    // 复制、钉图之后，最终图（Retina 原始像素）记进截图历史，元数据写明怎么用掉的；
    // 只是关掉截图界面（Esc / ⌘W）的不记。
    let keys = "drag:12,6,550,110 click:598,135";
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let entries = history(&h);
    assert_eq!(entries.len(), 1, "{out}");
    assert_eq!(entries[0]["ended"], "copied");
    assert_eq!(
        (entries[0]["width"].as_u64(), entries[0]["height"].as_u64()),
        (Some(1076), Some(208))
    );
    let png = h
        .data_file("capture-history")
        .join(format!("{}.png", entries[0]["id"]));
    assert_eq!(png_size(&png), (1076, 208));
    assert!(out.contains("history Copied 1076x208"), "{out}");

    let keys = "drag:100,10,400,100 click:569,125";
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let entries = history(&h);
    assert_eq!(entries.len(), 1, "{out}");
    assert_eq!(entries[0]["ended"], "pinned");

    let keys = "drag:100,10,400,100 cmd-w";
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let closed = line(&out, "self-test key cmd-w:");
    assert!(
        closed.contains("overlays=0") && closed.contains("\"cancel\""),
        "⌘W 应和 Esc 一样关掉截图界面：{closed}"
    );
    assert!(history(&h).is_empty(), "取消的截图不记：{out}");

    // 设置里关掉了截图历史：什么都不记。
    let h = capture_env(
        Helmp::new().config(|c| c["screenshot"] = serde_json::json!({"history": false})),
        "screenshot-capture",
        "drag:12,6,550,110 click:598,135",
    );
    let out = gui(&h);
    assert!(out.contains("[dry-run] copy image 1076x208"), "{out}");
    assert!(!h.data_file("capture-history").exists(), "{out}");
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_pin_zooms_with_the_wheel_and_closes_with_cmd_w() {
    // 钉图 300×90 点：往上滚放大、往下滚缩小。触控板滚 120 点 ≈ ×1.43，滚回去回到原大小；
    // 最大 800%；缩小时最短边不小于 16 点（这张 90 点高，最小 18%，比 10% 的下限先到）。
    // ⌘W 和 Esc 一样关掉钉图。缩小后滚轮要落在钉图里面才算（左上角附近，缩到多小都还在窗口里）；
    // 每步的尺寸后面若多出「gpui=…」，说明 GPUI 的视口没跟上窗口大小，工具栏和滚动区域会停在旧尺寸。
    let keys = concat!(
        "drag:100,10,400,100 click:569,125 scroll:150,45,120 ",
        "scroll:150,45,-120 scroll:5,5,-5000 scroll:5,5,-5000 scroll:5,5,-5000 ",
        "scroll:5,5,-5000 scroll:5,5,5000 scroll:5,5,5000 scroll:5,5,5000 ",
        "scroll:5,5,5000 scroll:5,5,5000 scroll:5,5,5000 scroll:5,5,5000 cmd-w"
    );
    let h = capture_env(Helmp::new(), "screenshot-capture", keys);
    let out = gui(&h);
    let zoomed = line(&out, "self-test key scroll:150,45,120:");
    assert!(zoomed.contains("pin_sizes=[\"430x129@143%\"]"), "{zoomed}");
    let back = line(&out, "self-test key scroll:150,45,-120:");
    assert!(back.contains("pin_sizes=[\"300x90@100%\"]"), "{back}");
    let sizes: Vec<&str> = out
        .lines()
        .filter(|line| line.starts_with("self-test key scroll:"))
        .collect();
    assert_eq!(sizes.len(), 13, "{out}");
    assert!(
        sizes[5].contains("pin_sizes=[\"53x16@18%\"]"),
        "{}",
        sizes[5]
    );
    assert!(
        sizes[12].contains("pin_sizes=[\"2400x720@800%\"]"),
        "{}",
        sizes[12]
    );
    let closed = line(&out, "self-test key cmd-w:");
    assert!(closed.contains("pins=0"), "{closed}");
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_ocr_result_has_the_keyboard_right_away() {
    // 识别结果窗口一出现键盘焦点就在它上面：不用先点一下，回车、⌘T、⌘W 立刻生效（⌘W 在「识别中」就能关）。
    // 识别要等 Vision，机器忙时会慢，所以多等一会儿。
    let keys = "drag:0,0,600,160 wait:20 enter";
    let h = capture_env(Helmp::new(), "screenshot", keys);
    let out = gui(&h);
    let opened = line(&out, "self-test key drag:");
    assert!(opened.contains("result_focused=Some(true)"), "{opened}");
    let entered = line(&out, "self-test key enter:");
    assert!(entered.contains("result=None"), "回车复制并关闭：{entered}");
    assert_eq!(
        entered.matches("[dry-run] copy text").count(),
        2,
        "自动复制一次、回车再复制一次：{entered}"
    );
    let entries = history(&h);
    assert_eq!(entries.len(), 1, "{out}");
    assert_eq!(entries[0]["ended"], "recognized");

    let h = capture_env(Helmp::new(), "screenshot", "drag:0,0,600,160 cmd-w");
    let out = gui(&h);
    let closed = line(&out, "self-test key cmd-w:");
    assert!(closed.contains("result=None"), "{closed}");

    let h = capture_env(Helmp::new(), "screenshot", "drag:0,0,600,160 wait:20 cmd-t");
    let out = gui(&h);
    let translated = line(&out, "self-test key cmd-t:");
    assert!(
        translated.contains("scope=Some(\"translate\")") && translated.contains("result=None"),
        "⌘T 带着文字进翻译：{translated}"
    );
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_history_reopens_as_a_pin_or_recognizes_text() {
    // 从面板的「截图历史」里：回车把那张图再钉到屏幕上（原始大小 600×160 点），⌘R 识别文字。
    let h = Helmp::new();
    let id = seed_history(&h, 1_700_000_000_000, "copied");
    let h = h
        .env("HELMP_NO_WELCOME", "1")
        .env("HELMP_SELF_TEST", "Screenshot History")
        .env("HELMP_SELF_TEST_KEYS", "tab enter");
    let out = gui(&h);
    let entered = line(&out, "self-test key tab:");
    assert!(
        entered.contains("scope=Some(\"screenshot:history\")"),
        "{entered}"
    );
    assert!(
        entered.contains(&format!("selected=\"screenshot:history:{id}\"")),
        "{entered}"
    );
    let pinned = line(&out, "self-test key enter:");
    assert!(pinned.contains("pins=1"), "{pinned}");
    assert!(pinned.contains("pin_sizes=[\"600x160@100%\"]"), "{pinned}");
    assert!(
        pinned.contains(&format!("reopen history-pin {id}")),
        "{pinned}"
    );
    assert_eq!(history(&h).len(), 1, "再钉一次不再新记一条：{out}");

    let h = Helmp::new();
    seed_history(&h, 1_700_000_000_000, "copied");
    let h = h
        .env("HELMP_NO_WELCOME", "1")
        .env("HELMP_SELF_TEST", "Screenshot History")
        .env("HELMP_SELF_TEST_KEYS", "tab cmd-r wait:20");
    let out = gui(&h);
    let done = line(&out, "self-test key wait:20");
    for expected in ["你好", "Huan", "quick brown fox"] {
        assert!(done.contains(expected), "识别结果缺少 {expected:?}：{done}");
    }
}

/// 录屏存进截图目录的 mp4（夹具模式下是占位文件）。
fn recordings(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .map(|read| {
            read.map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "mp4"))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_toolbar_record_tab_records_and_stop_button_saves() {
    // 截图工具栏最左的「Capture | Record」切到录屏 → 打开麦克风 → 开始录制：遮罩收起（录的是活的屏幕），
    // 浮条出现；点浮条上的停止 → mp4 存进截图目录、弹「已保存」提示。麦克风开关记进配置（下次沿用）。
    // 选区 (100,10)–(400,100)，工具栏从屏幕左边开始：Record 在 (124,125)；切过去后麦克风 (331,125)、
    // 开始录制 (456,125)；浮条上的停止在浮条右端 (215,18)。
    let keys = "drag:100,10,400,100 click:124,125 click:331,125 click:456,125 wait:1 click:215,18";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    );
    let out = gui(&h);
    let tab = line(&out, "self-test key click:124,125:");
    assert!(tab.contains("tab=Some(Record)"), "{tab}");
    let started = line(&out, "self-test key click:456,125:");
    assert!(started.contains("overlays=0"), "开录时遮罩要收起：{started}");
    assert!(
        started.contains("record start toolbar system=true mic=true"),
        "{started}"
    );
    assert!(started.contains("recording=toolbar"), "{started}");
    let stopped = line(&out, "self-test key click:215,18:");
    assert!(stopped.contains("record stop button"), "{stopped}");
    assert!(stopped.contains("recording=none"), "{stopped}");
    assert!(stopped.contains("toast Saved Helmp Recording"), "{stopped}");
    let saved = recordings(&shots);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(
        saved[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("Helmp Recording "),
        "{saved:?}"
    );
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(h.data_file("config.json")).unwrap()).unwrap();
    assert_eq!(config["screenshot"]["record_microphone"], true, "{config}");
    assert_eq!(config["screenshot"]["record_system_audio"], true, "{config}");
    assert_no_temp_left(&shots);
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_record_hotkey_starts_on_release_and_stops_on_second_press() {
    // 「区域录屏」快捷键：框选松手就开录（不出截图工具栏）；录制中再按一次同一个快捷键停止并保存。
    let keys = "drag:100,10,400,100 wait:1 hotkey:screenshot-record";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-record",
        keys,
    );
    let out = gui(&h);
    let opened = line(&out, "self-test hotkey screenshot-record:");
    assert!(opened.contains("overlays=1"), "{opened}");
    let started = line(&out, "self-test key drag:");
    assert!(started.contains("overlays=0"), "{started}");
    assert!(
        started.contains("record start hotkey system=true mic=false"),
        "{started}"
    );
    assert!(
        started.contains("recording=hotkey") && started.contains("rect=(100,10,300,90)"),
        "录的就是框出的区域：{started}"
    );
    let stopped = line(&out, "self-test key hotkey:screenshot-record:");
    assert!(stopped.contains("record stop hotkey"), "{stopped}");
    assert!(stopped.contains("recording=none"), "{stopped}");
    assert_eq!(recordings(&shots).len(), 1);
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_escape_stops_recording() {
    let keys = "drag:100,10,400,100 wait:1 escape";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-record",
        keys,
    );
    let out = gui(&h);
    let stopped = line(&out, "self-test key escape:");
    assert!(stopped.contains("record stop esc"), "{stopped}");
    assert!(stopped.contains("recording=none"), "{stopped}");
    assert_eq!(recordings(&shots).len(), 1);
    assert_no_temp_left(&shots);
}

/// 截图目录里除了 mp4 什么都没留下（录制用的隐藏临时目录收尾时要删掉）。
fn assert_no_temp_left(dir: &std::path::Path) {
    let left: Vec<_> = std::fs::read_dir(dir)
        .map(|read| {
            read.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| !name.ends_with(".mp4"))
                .collect()
        })
        .unwrap_or_default();
    assert!(left.is_empty(), "临时目录没收掉：{left:?}");
}

fn record_env(fake: &str, keys: &str) -> (Helmp, std::path::PathBuf) {
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-record",
        keys,
    )
    .env("HELMP_RECORD_FAKE", fake);
    (h, shots)
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_escape_while_the_native_start_hangs_cancels_it() {
    // 系统开流回调一直不来时按 Esc：这次停止不能丢（以前 Esc 监听要等开流完成才建），立即放弃开流、撤下窗口，
    // 不留文件。
    let keys = "drag:100,10,400,100 wait:1 escape wait:1 capture-debug";
    let (h, shots) = record_env("hang-start", keys);
    let out = gui(&h);
    let starting = line(&out, "self-test key wait:1: capture=");
    assert!(starting.contains("recording=starting"), "{starting}");
    let after = line(&out, "self-test key capture-debug:");
    assert!(after.contains("record cancelled esc while starting"), "{after}");
    assert!(after.contains("recording=none"), "{after}");
    assert!(recordings(&shots).is_empty());
    assert_no_temp_left(&shots);
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_native_start_that_never_calls_back_times_out() {
    // 开流回调一直不来：15 秒时限到了按失败收尾，界面不再一直显示忙，能重新开始。
    let (h, shots) = record_env("hang-start", "drag:100,10,400,100 wait:17 capture-debug");
    let out = gui(&h);
    let after = line(&out, "self-test key capture-debug:");
    assert!(after.contains("recording=none"), "{after}");
    assert!(after.contains("didn't start recording within 15 s"), "{after}");
    assert!(recordings(&shots).is_empty());
    assert_no_temp_left(&shots);
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_stop_that_never_calls_back_finishes_at_the_deadline() {
    // 停流回调一直不来：8 秒时限到了收尾（浮条撤下、能再开一次），按失败报出来。
    let (h, shots) = record_env("hang-stop", "drag:100,10,400,100 wait:1 escape wait:9 capture-debug");
    let out = gui(&h);
    let stopped = line(&out, "self-test key escape:");
    assert!(stopped.contains("record stop esc"), "{stopped}");
    assert!(stopped.contains("stopping=true"), "{stopped}");
    let after = line(&out, "self-test key capture-debug:");
    assert!(after.contains("recording=none"), "{after}");
    assert!(after.contains("didn't finish 8 s after stopping"), "{after}");
    assert!(recordings(&shots).is_empty());
    assert_no_temp_left(&shots);
}

#[test]
#[ignore = "开屏幕外的真实截图界面。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_quit_right_after_stop_waits_for_the_same_finish_signal() {
    // 点了停止、排队的任务还没跑就退出：停流请求在点停止那一轮就发出了，退出钩子立刻等到写完并存好，
    // 不会白等满 3 秒、留下没封尾的文件。
    let (h, shots) = record_env("", "drag:100,10,400,100 wait:1 record-quit");
    let out = gui(&h);
    let quit = line(&out, "self-test key record-quit:");
    let ms: u64 = quit
        .split("quit_ms=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .expect("quit_ms");
    assert!(ms < 1000, "退出钩子等了 {ms} ms：{quit}");
    assert!(quit.contains("record saved"), "{quit}");
    assert!(quit.contains("recording=none"), "{quit}");
    assert_eq!(recordings(&shots).len(), 1);
    assert_no_temp_left(&shots);
}

/// 存出来的 PNG 里文字标注默认色（红 #FF453A）像素的外框（像素坐标），没有就是 None。
fn red_bbox(path: &std::path::Path) -> Option<(usize, usize, usize, usize)> {
    color_bbox(path, |r, g, b| r > 200 && g < 120 && b < 120)
}

/// 存出来的 PNG 里满足 `is` 的像素的外框（像素坐标）。
fn color_bbox(
    path: &std::path::Path,
    is: impl Fn(u8, u8, u8) -> bool,
) -> Option<(usize, usize, usize, usize)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(std::fs::read(path).unwrap()))
        .read_info()
        .unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).unwrap();
    let channels = info.color_type.samples();
    let mut bbox: Option<(usize, usize, usize, usize)> = None;
    for y in 0..info.height as usize {
        for x in 0..info.width as usize {
            let offset = y * info.line_size + x * channels;
            let [r, g, b] = <[u8; 3]>::try_from(&buffer[offset..offset + 3]).unwrap();
            if is(r, g, b) {
                bbox = Some(match bbox {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    bbox
}

fn saved_png(shots: &std::path::Path, out: &str) -> std::path::PathBuf {
    let files: Vec<_> = std::fs::read_dir(shots)
        .unwrap_or_else(|err| panic!("{} 没有创建：{err}\n{out}", shots.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    files[0].clone()
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_text_tool_places_moves_and_bakes_text_into_the_png() {
    // 文字工具（T）：在选区里点一下出输入框，打中英文、回车落字；按住拖到别处；⌘S 存出的图里，
    // 字就在拖过去的位置（2 倍屏：选区 (100,10) 起，字左上角 (180,66.5) → 图里约 x=160 像素起）。
    let keys = "drag:100,10,400,100 t click:140,45 ~你好Helmp enter drag:150,45,190,75 wait:1 cmd-s";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    );
    let out = gui(&h);
    // 默认 14 pt：点下的位置落在第一行中间，左上角在点的左边、往上半行。
    let placed = line(&out, "self-test key enter:");
    assert!(placed.contains(r#"texts=[("你好Helmp", (140.0, 36.5))]"#), "{placed}");
    let moved = line(&out, "self-test key wait:1:");
    assert!(moved.contains(r#"texts=[("你好Helmp", (180.0, 66.5))]"#), "拖动后只剩新位置：{moved}");
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("toast Saved"), "{saved}");
    let png = saved_png(&shots, &out);
    let (x0, y0, _, _) = red_bbox(&png).unwrap_or_else(|| panic!("存出的图里没有文字：{out}"));
    assert!((158..=166).contains(&x0) && (110..=122).contains(&y0), "文字位置不对：{x0},{y0}");
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_text_escape_cancels_typing_and_cmd_s_keeps_unsubmitted_text() {
    // 正在输入时 Esc 只丢掉这段字，截图界面还开着；再打一段不按回车直接 ⌘S，存出的图里也要有它。
    let keys = "drag:100,10,400,100 t click:140,45 ~丢掉 escape click:140,45 ~Keep cmd-s";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    );
    let out = gui(&h);
    let cancelled = line(&out, "self-test key escape:");
    assert!(
        cancelled.contains("overlays=1") && cancelled.contains("texts=[]"),
        "Esc 只取消输入、不关截图：{cancelled}"
    );
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("toast Saved"), "{saved}");
    assert!(red_bbox(&saved_png(&shots, &out)).is_some(), "没按回车的字也要存进图里：{out}");
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_text_click_on_another_screen_places_the_draft_and_keeps_the_selection() {
    // 两块屏：在屏 0 框选并打字，再点屏 1。这一下算「点别处」：屏 0 的字落下，选区和标注都还在，
    // 没有残留的草稿（以前会清掉选区和标注，草稿却留在屏 0 的遮罩上，重新框选后还会冒出来）。
    let keys = "drag:100,10,400,100 t click:140,45 ~草稿 screen:1 click:50,50 wait:1 screen:0 cmd-s";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    )
    .env("HELMP_CAPTURE_FIXTURE_SCREENS", "2");
    let out = gui(&h);
    let typing = line(&out, "self-test key ~草稿:");
    assert!(typing.contains("overlays=2") && typing.contains("texting=Some(0)"), "{typing}");
    let after = line(&out, "self-test key wait:1:");
    assert!(
        after.contains("selection=Some((100.0, 10.0, 300.0, 90.0))")
            && after.contains(r#"texts=[("草稿", (140.0, 36.5))]"#)
            && after.contains("texting=None"),
        "跨屏点击要落字、保留选区：{after}"
    );
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("toast Saved"), "{saved}");
    assert!(red_bbox(&saved_png(&shots, &out)).is_some(), "{out}");
}

#[test]
#[ignore = "开真实的图形界面（屏幕外、不抢焦点，但菜单栏会短暂出现图标）。手动运行：cargo test --release --test e2e_capture -- --ignored"]
fn gui_text_cmd_s_from_the_hex_field_places_the_draft_and_saves() {
    // 打字途中去 HEX 框改成绿色，焦点还在 HEX 框里就按 ⌘S：字要按新颜色落下并保存（以前 ⌘S 被 HEX 框拦下，
    // 既不落字也不保存）。HEX 框在文字选项条上 (455,83)。
    let keys = "drag:100,10,400,100 t click:140,45 ~Green click:455,83 cmd-a ~00FF00 cmd-s";
    let h = Helmp::new();
    let shots = h.root.join("shots");
    let shots_for_config = shots.display().to_string();
    let h = capture_env(
        h.config(move |c| c["screenshot"] = serde_json::json!({ "save_dir": shots_for_config })),
        "screenshot-capture",
        keys,
    );
    let out = gui(&h);
    let saved = line(&out, "self-test key cmd-s:");
    assert!(saved.contains("toast Saved"), "HEX 框有焦点时 ⌘S 也要保存：{saved}");
    let png = saved_png(&shots, &out);
    assert!(
        color_bbox(&png, |r, g, b| g > 200 && r < 80 && b < 80).is_some(),
        "存出的图里要有按新颜色（绿）落下的字：{out}"
    );
}
