use super::*;
use crate::app::{Cmd, SCREENSHOT_PAGE};
use crate::screenshot::store;

/// 合成一张像截图的图片：浅色背景、标题栏和几块色块；`seed` 区分不同图片。
fn shot(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let accent = [[62u8, 172, 248], [48, 209, 88], [255, 196, 61], [242, 48, 70]][seed as usize % 4];
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
            let pixel = if fy < 0.08 { [40, 44, 52] }
                else if (0.08..0.11).contains(&fy) { accent }
                else if fx > 0.06 && fx < 0.30 && fy > 0.18 && fy < 0.86 { [226, 230, 238] }
                else if fx > 0.36 && fx < 0.94 && ((fy * 12.0) as u32 % 2 == 0) && fy > 0.2 && fy < 0.8 { [200 - seed * 20, 206, 214] }
                else { [246, 247, 250] };
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    rgba
}

fn library_with(h: &mut H, shots: &[(u32, u32)]) -> std::path::PathBuf {
    let root = crate::model::config_dir().join("截图");
    for (index, (w, hgt)) in shots.iter().enumerate() {
        let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(9, index as u32, 0, 0).unwrap();
        store::save_png(&shot(*w, *hgt, index as u8), *w, *hgt, &root, time).unwrap();
    }
    h.app.settings.screenshot_dir = root.display().to_string();
    root
}

/// 后台扫描和解码是真实线程：多跑几帧并稍等，直到条件满足。
fn settle(h: &mut H, mut done: impl FnMut(&H) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(h) {
        assert!(std::time::Instant::now() < deadline, "等待图库加载超时");
        h.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn open_page(h: &mut H) {
    h.app.show_page(SCREENSHOT_PAGE);
    h.hover(H::local(209.5, 100.0), 0.6);
}

fn text_shown(h: &H, needle: &str) -> bool {
    h.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(needle) && t.opacity_factor > 0.9))
}

fn cleanup_fixture() -> (H, std::path::PathBuf) {
    let mut h = H::new();
    h.today = "2026-11-09".into();
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
    let root = library_with(&mut h, &[]);
    for age in [-1, 0, 1, 2, 3, 6, 7, 8] {
        let at = (today - chrono::Duration::days(age)).and_hms_opt(10, 30, 0).unwrap();
        store::save_png(&shot(32, 20, 0), 32, 20, &root, at).unwrap();
    }
    open_page(&mut h);
    settle(&mut h, |h| h.app.shots.entries.len() == 8 && !h.app.shots.is_scanning());
    h.frame(vec![]);
    (h, root)
}

#[test]
fn cleanup_choices_show_counts_and_only_confirmed_snapshot_emits_a_command() {
    use crate::screenshot::cleanup::Scope;
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, root) = cleanup_fixture();
    for (scope, count) in Scope::ALL.into_iter().zip([8, 4, 2, 1, 3]) {
        h.cmds.clear();
        h.click_text("清空");h.frame(vec![]);
        for choice in Scope::ALL { assert!(text_shown(&h, choice.label())); }
        h.click_text(scope.label());h.frame(vec![]);
        assert!(text_shown(&h, &format!("将 {count} 张截图移入回收站？")));
        h.click(H::local(249.0,174.0)); // 再次点击最后一个快捷选项所在的位置不能确认清理。
        assert!(!h.cmds.iter().any(|cmd| matches!(cmd, Cmd::ScreenshotCleanup(_))));
        h.click_text("取消");h.frame(vec![]);
        assert!(!h.cmds.iter().any(|cmd| matches!(cmd, Cmd::ScreenshotCleanup(_))));
    }
    h.click_text("清空");h.frame(vec![]);h.click_text("今天的");h.frame(vec![]);
    // 确认界面出现后新增截图，不扩充已经展示给用户的清理范围。
    let at = chrono::NaiveDate::from_ymd_opt(2026, 11, 9).unwrap().and_hms_opt(12, 0, 0).unwrap();
    let new = store::save_png(&shot(32, 20, 1), 32, 20, &root, at).unwrap();
    h.app.shots.entries.push(store::Entry { path: new.clone(), key: store::parse_name(new.file_name().unwrap().to_str().unwrap()).unwrap() });
    h.click_text("移入回收站");h.frame(vec![]);
    h.click(H::local(249.0, 207.0));
    let requests: Vec<_> = h.cmds.iter().filter_map(|cmd| if let Cmd::ScreenshotCleanup(request)=cmd {Some(request)} else {None}).collect();
    assert_eq!(requests.len(),1,"处理中不接受重复确认");
    assert_eq!(requests[0].root,root);
    assert_eq!(requests[0].paths.len(),1);
    assert!(!requests[0].paths.contains(&new));
    assert!(new.exists(),"界面测试不删除实际截图");
}

#[test]
fn cleanup_cancel_escape_directory_change_and_partial_results_keep_other_images() {
    use crate::screenshot::cleanup::Report;
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, root) = cleanup_fixture();
    h.click_text("清空");h.frame(vec![]);
    h.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    h.frame(vec![]);assert!(!text_shown(&h,"清空截图"));
    h.click_text("清空");h.frame(vec![]);h.click(H::local(50.0,80.0));h.frame(vec![]);
    assert!(!text_shown(&h,"清空截图"),"点击弹层外部关闭且不执行清理");
    h.click_text("清空");h.frame(vec![]);h.click_text("所有");h.frame(vec![]);
    let other = crate::model::config_dir().join("other-shots");
    h.app.settings.screenshot_dir = other.display().to_string();h.frame(vec![]);
    assert!(!text_shown(&h,"将 8 张截图移入回收站？"));
    assert!(!h.cmds.iter().any(|cmd|matches!(cmd,Cmd::ScreenshotCleanup(_))));
    h.app.settings.screenshot_dir=root.display().to_string();h.frame(vec![]);
    settle(&mut h,|h|h.app.shots.entries.len()==8&&!h.app.shots.is_scanning());
    let removed=h.app.shots.entries[0].path.clone();
    let kept=h.app.shots.entries[1].path.clone();
    std::fs::remove_file(&removed).unwrap(); // 仅移除本测试自动生成的临时文件，模拟后台成功。
    h.app.screenshot_cleanup_finished(&root,Ok(Report{total:2,removed:vec![removed.clone()],failed:1,first_error:Some("模拟拒绝".into()),cancelled:false}));
    assert!(!h.app.shots.entries.iter().any(|entry|entry.path==removed));
    assert!(h.app.shots.entries.iter().any(|entry|entry.path==kept));
    h.frame(vec![]);settle(&mut h,|h|!h.app.shots.is_scanning());
    assert_eq!(h.app.shots.entries.len(),7);
    assert!(kept.exists());
}

#[test]
fn screenshot_toolbar_does_not_overlap_playing_music_header_or_thumbnails() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, _) = cleanup_fixture();
    h.media = crate::smtc::NowPlaying { source:"cloudmusic.exe".into(),title:"测试音乐".into(),playing:true,playback_type:crate::smtc::MediaKind::Music,..Default::default() };
    h.hover(H::local(209.5,100.0),0.5);
    assert!(h.app.media.is_music());
    let rect = |clear| h.ctx.read_response(egui::Id::new(("card",true,("shot-toolbar",clear)))).unwrap().rect;
    let (new,clear)=(rect(false),rect(true));
    assert!(new.top()>H::local(0.0,36.0).y && clear.top()>H::local(0.0,36.0).y);
    assert!(new.right()<H::local(83.5,0.0).x && clear.left()>H::local(335.5,0.0).x);
    let main = h.ctx.read_response(egui::Id::new(("card-drag",true,"shot-main"))).unwrap().rect;
    for id in ["nav-l", "nav-r"] {
        let nav = h.ctx.read_response(egui::Id::new(("card",true,id))).unwrap().rect;
        assert!(!main.intersects(nav), "功能翻页箭头不能覆盖图片或拦截图片拖动");
    }
    for dir in [-1isize, 1] {
        let arrow = h.ctx.read_response(egui::Id::new(("card",true,("shot-arrow",dir)))).unwrap().rect;
        assert!(main.contains_rect(arrow), "切图箭头应位于图片区域内");
    }
    h.cmds.clear();h.click_text("新截图");
    assert!(h.cmds.contains(&Cmd::BeginScreenshot));
}

#[test]
fn screenshot_page_arrows_follow_visible_page_order_with_or_without_images() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for shots in [vec![], vec![(320, 200), (320, 200)]] {
        let mut h = H::new();
        library_with(&mut h, &shots);
        h.app.settings.page_order = [0, 1, 2, 9, 8, 11, 3, 4, 5, 6, 7, 10];
        open_page(&mut h);
        settle(&mut h, |h| h.app.shots.entries.len() == shots.len() && !h.app.shots.is_scanning());
        h.frame(vec![]);
        let selected = h.app.shots.selected;
        h.click(H::local(383.0, 219.0));
        assert_eq!(h.app.page(), SCREENSHOT_PAGE, "底部原功能按钮已移除");
        if shots.is_empty() {
            h.click_text("清空"); h.frame(vec![]);
            assert!(!text_shown(&h, "清空截图"), "空图库不打开清空弹层");
        }
        h.click(H::local(398.0, 68.0));
        assert_eq!(h.app.page(), crate::app::SYSTEM_PAGE, "右箭头切功能页并跳过隐藏的工资页");
        assert_eq!(h.app.shots.selected, selected, "切功能页不切截图");
        h.hover(H::local(398.0, 68.0), 0.6);
        assert!(h.app.open, "光标仍在翻页箭头处时保持展开");
        open_page(&mut h);
        h.click(H::local(21.0, 68.0));
        assert_eq!(h.app.page(), 2, "左箭头遵循自定义页面顺序");
        assert_eq!(h.app.shots.selected, selected);
    }
}

#[test]
fn screenshot_preview_page_arrow_dismisses_preview_and_keeps_the_selected_tab() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    library_with(&mut h, &[(320, 200)]);
    open_page(&mut h);
    settle(&mut h, |h| h.app.shots.entries.len() == 1 && h.app.shots.loaded() == 1);
    let path = h.app.shots.entries[0].path.clone();
    let ctx = h.ctx.clone();
    h.app.screenshot_saved(&ctx, &path, std::sync::Arc::new(crate::screenshot::library::images(320, 200, &shot(320, 200, 0))), Some(1));
    h.hover(H::local(209.5, 100.0), 0.5);
    settle(&mut h, |h| !h.app.shots.is_scanning());
    h.click_text("清空");h.frame(vec![]);
    assert!(text_shown(&h,"清空截图"),"成功预览也提供清理入口");
    h.click(H::local(398.0, 68.0));
    assert!(!h.app.screenshot_preview_active(), "功能翻页应结束截图预览");
    assert_eq!(h.app.page(), crate::app::HOURGLASS_PAGE);
    h.hover(Pos2::new(WIN_W / 2.0, 260.0), 0.6);
    assert!(!h.app.open, "离开面板后按正常延迟收起，不再滞留 4 秒");
    h.hover(Pos2::new(WIN_W / 2.0, 12.0), 0.8);
    assert!(h.app.open);
    assert_eq!(h.app.page(), crate::app::HOURGLASS_PAGE, "重新展开保留用户主动切换的功能页");
}

#[test]
fn cleanup_dialog_closes_on_collapse_and_preview_dir_change_and_keeps_failure_preview() {
    use crate::screenshot::cleanup::Report;
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, root) = cleanup_fixture();
    // 移开鼠标收起岛后，再次展开不应残留之前的确认弹层。
    h.click_text("清空"); h.frame(vec![]); h.click_text("所有"); h.frame(vec![]);
    assert!(text_shown(&h, "将 8 张截图移入回收站？"));
    h.hover(Pos2::new(WIN_W / 2.0, 320.0), 4.5);
    assert!(!h.app.open);
    h.hover(Pos2::new(WIN_W / 2.0, 12.0), 0.8);
    assert!(h.app.open && !text_shown(&h, "清空截图"), "岛收起应关闭未确认的清理弹层");

    // 成功预览中切换目录应同步关闭清理弹层。
    let path = h.app.shots.entries[0].path.clone();
    let ctx = h.ctx.clone();
    h.app.screenshot_saved(&ctx, &path, std::sync::Arc::new(crate::screenshot::library::images(320, 200, &shot(320, 200, 0))), Some(1));
    h.hover(H::local(209.5, 100.0), 0.5);
    settle(&mut h, |h| !h.app.shots.is_scanning());
    h.click_text("清空"); h.frame(vec![]);
    assert!(text_shown(&h, "清空截图"));
    h.app.settings.screenshot_dir = crate::model::config_dir().join("other-preview-shots").display().to_string();
    h.frame(vec![]);
    assert!(!text_shown(&h, "清空截图"), "预览中切换目录应关闭清理弹层");

    // 清理完成变空时，不能误关正在显示的保存失败预览。
    h.app.settings.screenshot_dir = root.display().to_string();
    h.frame(vec![]);
    settle(&mut h, |h| h.app.shots.entries.len() == 8 && !h.app.shots.is_scanning());
    let removed: Vec<_> = h.app.shots.entries.iter().map(|entry| entry.path.clone()).collect();
    h.app.screenshot_save_failed(&ctx, "保存失败".into(), std::sync::Arc::new(crate::screenshot::library::images(320, 200, &shot(320, 200, 1))), 1);
    h.app.screenshot_cleanup_finished(&root, Ok(Report { total: removed.len(), removed, failed: 0, first_error: None, cancelled: false }));
    h.frame(vec![]);
    assert!(h.app.screenshot_preview_active() && text_shown(&h, "截图未能保存"), "清理清空图库时不关闭保存失败预览");
}

#[test]
fn page_lists_the_folder_newest_first_and_switches_with_arrows_keys_wheel_and_thumbnails() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    library_with(&mut h, &[(800, 450), (450, 800), (1200, 300)]);
    open_page(&mut h);
    settle(&mut h, |h| h.app.shots.entries.len() == 3 && h.app.shots.loaded() >= 3);
    h.frame(vec![]);
    let names: Vec<_> = h.app.shots.entries.iter().map(|e| e.path.file_name().unwrap().to_string_lossy().to_string()).collect();
    assert_eq!(names, ["截图_20261108_090200_000.png", "截图_20261108_090100_000.png", "截图_20261108_090000_000.png"]);
    assert!(text_shown(&h, "1 / 3"));
    // 右箭头（悬停预览区时出现）
    h.click(H::local(359.0, 103.0));
    assert_eq!(h.app.shots.selected, 1);
    // 方向键在截图页切图，不翻页
    h.frame(vec![egui::Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    assert_eq!((h.app.shots.selected, h.app.page), (2, SCREENSHOT_PAGE));
    h.frame(vec![egui::Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    assert_eq!((h.app.shots.selected, h.app.page), (2, SCREENSHOT_PAGE), "到头不跳到其他功能页");
    // 内容区滚轮切图（向上更新）；标题行滚轮仍翻页
    h.hover(H::local(209.5, 100.0), 0.3);
    h.wheel(40.0);
    assert_eq!((h.app.shots.selected, h.app.page), (1, SCREENSHOT_PAGE));
    // 缩略图：选中项居中，左边一格是更新的一张
    h.hover(H::local(209.5, 100.0), 0.3);
    h.click(H::local(209.5 - 52.0, 188.0));
    assert_eq!(h.app.shots.selected, 0);
    h.hover(H::local(210.0, 18.0), 0.3);
    h.wheel(-40.0);
    assert_ne!(h.app.page, SCREENSHOT_PAGE, "标题行滚轮翻页");
}

#[test]
fn actions_emit_open_copy_reveal_and_delete_only_after_confirmation() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    library_with(&mut h, &[(800, 450), (640, 480)]);
    open_page(&mut h);
    settle(&mut h, |h| h.app.shots.entries.len() == 2 && h.app.shots.loaded() >= 2);
    let current = h.app.shots.entries[0].path.clone();
    for label in ["查看原图", "复制", "打开文件夹"] { h.hover(H::local(209.5, 100.0), 0.2); h.click_text(label); }
    assert!(h.cmds.contains(&Cmd::Open(current.clone())));
    assert!(h.cmds.contains(&Cmd::ScreenshotCopy(current.clone())));
    assert!(h.cmds.contains(&Cmd::Reveal(current.clone())));
    h.click_text("删除");
    h.frame(vec![]);
    assert!(!h.cmds.iter().any(|cmd| matches!(cmd, Cmd::ScreenshotDelete(_))), "删除先确认");
    assert!(text_shown(&h, "将此截图移入回收站？"));
    h.click_text("取消");
    h.frame(vec![]);
    assert!(!text_shown(&h, "将此截图移入回收站？"));
    h.click_text("删除");
    h.frame(vec![]);
    h.click_text("移入回收站");
    assert!(h.cmds.contains(&Cmd::ScreenshotDelete(current.clone())));
    h.app.screenshot_deleted(&current, Ok(true));
    assert_eq!(h.app.shots.entries.len(), 1);
}

#[test]
fn saved_screenshot_reopens_the_gallery_after_each_preview_close() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    let root = library_with(&mut h, &[(800, 450)]);
    h.app.settings.notifications = false;
    h.app.page = 1;
    h.app.subpage = Some(1);
    h.frame(vec![]);
    let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(10, 0, 0, 0).unwrap();
    let rgba = shot(1000, 600, 3);
    let path = store::save_png(&rgba, 1000, 600, &root, time).unwrap();
    let images = std::sync::Arc::new(crate::screenshot::library::images(1000, 600, &rgba));
    let ctx = h.ctx.clone();
    h.app.screenshot_saved(&ctx, &path, images.clone(), Some(1));
    for _ in 0..30 { h.frame(vec![]); }
    assert!(h.app.open && h.app.screenshot_preview_active(), "无鼠标悬停也自动展开");
    assert!(text_shown(&h, "截图已保存") && text_shown(&h, "正在复制"));
    h.app.screenshot_copied(Ok(()), Some(1));
    h.frame(vec![]);
    assert!(text_shown(&h, "已复制到剪贴板"));
    assert_eq!(h.app.page(), SCREENSHOT_PAGE, "成功截图后停留在截图页");
    assert!(h.app.subpage.is_none(), "离开原页面的快捷设置");
    settle(&mut h, |h| h.app.shots.entries.len() == 2);
    assert_eq!(h.app.shots.entries[0].path, path, "新截图排在最前并选中");
    for _ in 0..(8 * 60) { h.frame(vec![]); }
    assert!(!h.app.screenshot_preview_active(), "不悬停 8 秒后收起");
    for _ in 0..30 { h.frame(vec![]); }
    assert!(!h.app.open);
    h.hover(Pos2::new(WIN_W / 2.0, 12.0), 0.8);
    assert!(h.app.open && text_shown(&h, "截图"), "超时收起后再次展开图库");
    assert_eq!(h.app.shots.entries[h.app.shots.selected].path, path);

    // 悬停后保持展开，离开后收起
    h.app.screenshot_saved(&ctx, &path, images.clone(), Some(2));
    h.hover(H::local(209.5, 100.0), 10.0);
    assert!(h.app.screenshot_preview_active(), "鼠标在岛上时不收起");
    h.hover(Pos2::new(WIN_W / 2.0, 260.0), 0.5);
    assert!(!h.app.screenshot_preview_active(), "离开后收起");
    h.hover(Pos2::new(WIN_W / 2.0, 12.0), 0.8);
    assert_eq!(h.app.page(), SCREENSHOT_PAGE);
    assert!(h.app.open && text_shown(&h, "截图"), "移开收起后再次展开图库");

    // 主动关闭预览也保留截图页。
    h.app.screenshot_saved(&ctx, &path, images, Some(3));
    h.hover(H::local(209.5, 100.0), 0.5);
    h.click(H::local(394.0, 18.0));
    assert!(!h.app.screenshot_preview_active());
    h.hover(Pos2::new(WIN_W / 2.0, 260.0), 0.5);
    h.hover(Pos2::new(WIN_W / 2.0, 12.0), 0.8);
    assert!(h.app.open && text_shown(&h, "截图"));
    assert_eq!(h.app.shots.entries[h.app.shots.selected].path, path);
}

#[test]
fn editing_a_draft_gets_a_toast_instead_of_the_preview() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    let root = library_with(&mut h, &[]);
    h.app.page = 4;
    h.app.adding = true;
    h.app.buf = "未完成的待办".into();
    let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(11, 0, 0, 0).unwrap();
    let rgba = shot(300, 200, 1);
    let path = store::save_png(&rgba, 300, 200, &root, time).unwrap();
    let ctx = h.ctx.clone();
    h.app.screenshot_saved(&ctx, &path, std::sync::Arc::new(crate::screenshot::library::images(300, 200, &rgba)), Some(1));
    assert!(!h.app.screenshot_preview_active() && h.app.adding, "草稿保留，不弹预览");
    assert_eq!(h.app.page(), 4, "编辑过程中不强制换页");
    assert_eq!(h.app.buf, "未完成的待办");
}

#[test]
fn save_failure_keeps_the_image_and_offers_retry_folder_copy_and_discard() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    h.app.settings.notifications = false;
    h.app.page = 0;
    h.frame(vec![]);
    let rgba = shot(800, 450, 0);
    let ctx = h.ctx.clone();
    h.app.screenshot_save_failed(&ctx, "无法创建截图目录 E:/截图：系统找不到指定的路径。".into(), std::sync::Arc::new(crate::screenshot::library::images(800, 450, &rgba)), 1);
    for _ in 0..30 { h.frame(vec![]); }
    assert!(h.app.open && text_shown(&h, "截图未能保存") && text_shown(&h, "系统找不到指定的路径"));
    assert_eq!(h.app.page(), 0, "保存失败不改变停留页");
    for (label, cmd) in [("重试", Cmd::ScreenshotRetrySave), ("另选目录", Cmd::ScreenshotChooseFolder), ("复制图片", Cmd::ScreenshotCopyFailed), ("放弃", Cmd::ScreenshotDiscardFailed)] {
        h.click_text(label);
        assert!(h.cmds.contains(&cmd), "{label}");
    }
    // 失败状态比普通的 8 秒多留一会儿
    for _ in 0..(12 * 60) { h.frame(vec![]); }
    assert!(h.app.screenshot_preview_active());
    h.app.clear_screenshot_failure(true);
    assert!(!h.app.screenshot_preview_active(), "放弃后收起");
    h.app.show_screenshot_failure();
    assert!(!h.app.screenshot_preview_active(), "没有待处理的失败时不展开");
    assert_eq!(h.app.page(), 0);
}

#[test]
fn copy_result_reaches_the_matching_preview_even_when_it_arrives_first() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    let root = library_with(&mut h, &[]);
    h.app.settings.notifications = false;
    h.frame(vec![]);
    let ctx = h.ctx.clone();
    let save = |h: &mut H, minute: u32, seq: u64| {
        let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(13, minute, 0, 0).unwrap();
        let rgba = shot(320, 200, minute as u8);
        let path = store::save_png(&rgba, 320, 200, &root, time).unwrap();
        h.app.screenshot_saved(&ctx, &path, std::sync::Arc::new(crate::screenshot::library::images(320, 200, &rgba)), Some(seq));
    };
    // 复制结果先到，“已保存”后到：预览一开始就显示已复制。
    h.app.screenshot_copied(Ok(()), Some(7));
    save(&mut h, 1, 7);
    for _ in 0..30 { h.frame(vec![]); }
    assert!(text_shown(&h, "已复制到剪贴板"));
    // 下一张截图的复制结果不能落到这张的预览上。
    h.app.screenshot_copied(Err("剪贴板被占用".into()), Some(8));
    for _ in 0..30 { h.frame(vec![]); }
    assert!(text_shown(&h, "已复制到剪贴板") && !text_shown(&h, "未能复制"));
    save(&mut h, 2, 8);
    for _ in 0..30 { h.frame(vec![]); }
    assert!(text_shown(&h, "未能复制"), "第二张的预览显示它自己的复制结果");
    // 重试保存（没有序号）不显示复制状态。
    save(&mut h, 3, 0);
    h.app.screenshot_saved(&ctx, &h.app.shots.entries[0].path.clone(), std::sync::Arc::new(crate::screenshot::library::images(2, 2, &[0; 16])), None);
    for _ in 0..30 { h.frame(vec![]); }
    assert!(!text_shown(&h, "正在复制") && !text_shown(&h, "已复制到剪贴板"));
}

#[test]
fn idle_page_does_not_rescan_every_second_but_reentering_does() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    library_with(&mut h, &[(400, 300)]);
    open_page(&mut h);
    settle(&mut h, |h| h.app.shots.entries.len() == 1 && !h.app.shots.is_scanning());
    // 空闲时岛每秒才重绘一次：时间跳过 1.5 秒也不能重新扫描（扫描会清理目录，打扰正在进行的保存）。
    for _ in 0..3 { h.t += 1.5; h.frame(vec![]); assert!(!h.app.shots.is_scanning(), "空闲重绘不应触发扫描"); }
    // 离开再回来：重新扫描。
    h.app.show_page(0);
    for _ in 0..30 { h.frame(vec![]); }
    h.app.show_page(SCREENSHOT_PAGE);
    for _ in 0..40 { h.frame(vec![]); if h.app.shots.is_scanning() { break; } }
    settle(&mut h, |h| !h.app.shots.is_scanning());
}

#[test]
fn ending_the_otp_preview_underneath_keeps_the_screenshot_preview_open() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = H::new();
    let root = library_with(&mut h, &[]);
    h.app.settings.notifications = false;
    h.frame(vec![]);
    let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(14, 0, 0, 0).unwrap();
    let rgba = shot(320, 200, 1);
    let path = store::save_png(&rgba, 320, 200, &root, time).unwrap();
    let ctx = h.ctx.clone();
    h.app.screenshot_saved(&ctx, &path, std::sync::Arc::new(crate::screenshot::library::images(320, 200, &rgba)), Some(1));
    // 截图预览期间收到验证码，然后按 Esc 结束验证码预览（它在截图预览下面）。
    h.app.mail.accounts = vec![crate::mail::Account { email: "preview@example.com".into(), provider: crate::mail::Provider::Qq, custom: None, enabled: true }];
    h.app.mail_event_at(crate::mail::Event::Mail { item: crate::mail::Item {
        account: "preview@example.com".into(), from: "岛仔测试".into(), subject: "确认登录".into(), time: "14:00".into(),
        received_unix: Some(chrono::Utc::now().timestamp()), code: Some("482913".into()), summary: "验证码 482913".into(),
        links: vec![], meeting: None, uid: 1 }, new: true, updates: vec![] }, h.t);
    for _ in 0..30 { h.frame(vec![]); }
    assert!(h.app.mail.preview.is_some(), "验证码预览照常开始");
    h.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    assert!(h.app.mail.preview.is_none());
    for _ in 0..20 { h.frame(vec![]); }
    assert!(h.app.open && h.app.screenshot_preview_active(), "截图预览还在时不能收起岛");
    assert!((h.app.expanded_height() - crate::screenshot_ui::HEIGHT).abs() < 0.1);
}

#[test]
#[ignore = "按需生成截图页版式图：设置 DAOZAI_SCREENSHOT_PREVIEW 为输出目录"]
fn screenshot_layout_gallery() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dest = std::path::PathBuf::from(std::env::var_os("DAOZAI_SCREENSHOT_PREVIEW").expect("需指定预览目录"));
    std::fs::create_dir_all(&dest).unwrap();
    let ppp = 2.0;
    let (cw, ch) = ((crate::app::CANVAS_W * ppp) as usize, (WIN_H * ppp) as usize);
    // 每一帧都把纹理变化交给光栅器，包括等待解码的帧，否则先前上传的截图纹理会缺失。
    fn step(h: &mut H, raster: &mut crate::preview_raster::Raster, ppp: f32, cursor: Option<(f32, f32)>) -> egui::FullOutput {
        h.t += 1.0 / 60.0;
        let env = Env { t: h.t, clock: "12:00:05".into(), today: "2026-11-08".into(), date: "11月8日 周日".into(), media: h.media.clone(),
            cursor: Some(cursor.map_or(Pos2::new(WIN_W / 2.0, 12.0), |(x, y)| H::local(x, y))), ..Default::default() };
        let events = cursor.map(|(x, y)| vec![egui::Event::PointerMoved(H::local(x, y))]).unwrap_or_default();
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(crate::app::CANVAS_W, WIN_H))), time: Some(h.t), events,
            viewports: std::iter::once((egui::ViewportId::ROOT, egui::ViewportInfo { native_pixels_per_point: Some(ppp), ..Default::default() })).collect(), ..Default::default() };
        let app = &mut h.app;
        let out = h.ctx.run(raw, |ctx| { egui::CentralPanel::default().frame(egui::Frame::new()).show(ctx, |ui| { app.frame(ui, Rect::from_min_size(Pos2::ZERO, egui::vec2(WIN_W, WIN_H)), &env); }); });
        raster.update_textures(&out.textures_delta);
        out
    }
    // (名称, 截图尺寸列表, 选中序号, 光标位置, 操作)
    let cases: [(&str, Vec<(u32, u32)>, usize, Option<(f32, f32)>, &str); 12] = [
        ("page-landscape", vec![(1600, 900), (1920, 1080), (900, 1400), (2400, 600), (1280, 800)], 1, Some((209.5, 100.0)), ""),
        ("page-portrait", vec![(1600, 900), (900, 1400), (1280, 800)], 1, None, ""),
        ("page-wide-strip", vec![(3000, 400), (1600, 900)], 0, None, ""),
        ("page-confirm-delete", vec![(1600, 900), (1280, 800)], 0, None, "delete"),
        ("page-empty", vec![], 0, None, ""),
        ("page-glass", vec![(1600, 900), (1280, 800)], 0, None, "glass"),
        ("cleanup-menu", vec![(1600, 900), (1280, 800)], 0, None, "cleanup"),
        ("cleanup-confirm", vec![(1600, 900), (1280, 800)], 0, None, "cleanup-confirm"),
        ("preview-saved", vec![(1600, 900), (1280, 800)], 0, None, "preview-ok"),
        ("preview-copying", vec![(1600, 900)], 0, None, "preview"),
        ("preview-timed", vec![(1600, 900)], 0, Some((209.5,260.0)), "preview"),
        ("preview-save-failed", vec![], 0, None, "failure"),
    ];
    for (name, shots, selected, cursor, action) in cases {
        let mut h = H::new();
        h.app.settings.pet = false;
        h.app.settings.notifications = false;
        h.media = crate::smtc::NowPlaying { source:"cloudmusic.exe".into(), title: "布局测试音乐".into(), playing: true, playback_type: crate::smtc::MediaKind::Music, ..Default::default() };
        if action == "glass" { h.app.settings.skin = crate::model::Skin::GlassDark; }
        let mut raster = crate::preview_raster::Raster::new(cw, ch);
        let root = library_with(&mut h, &shots);
        if action == "failure" {
            h.app.page = 0;
            step(&mut h, &mut raster, ppp, None);
            let rgba = shot(1440, 900, 3);
            let ctx = h.ctx.clone();
            h.app.screenshot_save_failed(&ctx, "无法创建截图目录 E:/截图：系统找不到指定的路径。".into(), std::sync::Arc::new(crate::screenshot::library::images(1440, 900, &rgba)), 1);
        } else if action.starts_with("preview") {
            h.app.page = 0;
            step(&mut h, &mut raster, ppp, None);
            let time = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_milli_opt(12, 0, 0, 0).unwrap();
            let rgba = shot(1440, 900, 2);
            let saved = store::save_png(&rgba, 1440, 900, &root, time).unwrap();
            let ctx = h.ctx.clone();
            h.app.screenshot_saved(&ctx, &saved, std::sync::Arc::new(crate::screenshot::library::images(1440, 900, &rgba)), Some(1));
            if action == "preview-ok" { h.app.screenshot_copied(Ok(()), Some(1)); }
        } else {
            h.app.show_page(SCREENSHOT_PAGE);
        }
        let expected = shots.len() + usize::from(action.starts_with("preview"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut frames = 0;
        loop {
            let out = step(&mut h, &mut raster, ppp, cursor);
            raster.free_textures(&out.textures_delta);
            frames += 1;
            let ready = h.app.shots.entries.len() >= expected && h.app.shots.loaded() >= h.app.shots.entries.len().min(4);
            // 列表加载完再选中、进入删除确认，然后多跑几帧等邻近的图解码、动画结束。
            if ready && frames < 1000 {
                for _ in 0..selected { h.app.shots.step(1); }
                if action == "delete" { h.app.shots.ask_delete(); }
                if action.starts_with("cleanup") { h.app.shots.preview_cleanup_dialog((action=="cleanup-confirm").then_some(crate::screenshot::cleanup::Scope::All),chrono::NaiveDate::from_ymd_opt(2026,11,8).unwrap()); }
                frames = 1000;
            }
            if frames > 1060 && ready { break; }
            assert!(std::time::Instant::now() < deadline, "等待图库加载超时：{name}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let out = step(&mut h, &mut raster, ppp, cursor);
        raster.buf.fill([0.93, 0.94, 0.96, 1.0]);
        raster.draw(&h.ctx.tessellate(out.shapes, out.pixels_per_point), out.pixels_per_point);
        let mut rgba = Vec::new(); raster.to_rgba8(&mut rgba);
        let image = image::RgbaImage::from_raw(cw as u32, ch as u32, rgba).unwrap();
        image::imageops::crop_imm(&image, ((WIN_W - PW) / 2.0 * ppp - 20.0) as u32, 0, (PW * ppp + 40.0) as u32, (262.0 * ppp) as u32).to_image().save(dest.join(format!("{name}.png"))).unwrap();
        raster.free_textures(&out.textures_delta);
    }
}

#[test]
#[ignore = "按需生成设置 → 截图的画面：设置 DAOZAI_SCREENSHOT_PREVIEW 为输出目录"]
fn screenshot_settings_gallery() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dest = std::path::PathBuf::from(std::env::var_os("DAOZAI_SCREENSHOT_PREVIEW").expect("需指定预览目录"));
    std::fs::create_dir_all(&dest).unwrap();
    for (name, hotkey, label, status) in [("settings-ok", "alt_a", "Alt + A", "Alt + A 已启用。"),
        ("settings-conflict", "alt_a", "", "Alt + A 已被其他程序占用（常见是微信截图），请换一个快捷键，或关掉占用它的程序后重新选择。")] {
        let mut h = H::new();
        h.app.settings.screenshot_hotkey = hotkey.into();
        h.app.set_screenshot_hotkey_status(label, status.into());
        h.app.settings_tab = crate::screenshot_ui::SETTINGS_TAB; h.app.open_settings(); h.ctx.set_embed_viewports(false);
        let mut raster = crate::preview_raster::Raster::new(760, 640);
        for frame in 0..4 {
            let output = std::sync::Arc::new(Mutex::new(None)); let capture = output.clone();
            let time = frame as f64 * 0.02;
            egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
                let id = viewport.ids.this;
                let raw = egui::RawInput { viewport_id: id, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(760.0, 640.0))), time: Some(time), viewports: std::iter::once((id, egui::ViewportInfo::default())).collect(), ..Default::default() };
                *capture.lock().unwrap() = Some(ctx.run(raw, |ctx| (viewport.viewport_ui_cb)(ctx)));
            });
            let parent = h.ctx.run(egui::RawInput::default(), |ctx| h.app.settings_ui(ctx, false));
            let child = output.lock().unwrap().take().unwrap();
            let mut set: Vec<_> = parent.textures_delta.set.iter().chain(&child.textures_delta.set).cloned().collect();
            set.sort_by_key(|(_, delta)| delta.pos.is_some());
            raster.update_textures(&egui::TexturesDelta { set, free: vec![] });
            if frame == 3 {
                raster.buf.fill([0.0, 0.0, 0.0, 1.0]);
                raster.draw(&h.ctx.tessellate(child.shapes, child.pixels_per_point), child.pixels_per_point);
                let mut rgba = Vec::new(); raster.to_rgba8(&mut rgba);
                image::save_buffer(dest.join(format!("{name}.png")), &rgba, 760, 640, image::ColorType::Rgba8).unwrap();
            }
        }
    }
}
