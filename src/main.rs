#![cfg_attr(windows, windows_subsystem = "windows")]
//! Windows 外壳：无边框透明窗口 + 托盘 + 系统数据，界面全部交给 `daozai::app::App`。

use eframe::egui::{self, Color32, Pos2};
use daozai::app::{self, App, Cmd, Env, Options};
use daozai::smtc;
use daozai::poll_clock::PollClock;
use std::time::{Duration, Instant};

mod diagnostics;
mod graphics;

struct Shell {
    app: App,
    t0: Instant,
    #[cfg(windows)]
    frame_at: Instant,
    /// 上一帧岛在形变：这一帧开头用 DwmFlush 对齐屏幕合成。
    #[cfg(windows)]
    vblank: bool,
    media: smtc::Shared,
    media_sources: smtc::Sources,
    seek_rx: Option<std::sync::mpsc::Receiver<bool>>,
    media_control:Option<smtc::ControlWorker>,
    _resource_monitor:Option<daozai::resources::Monitor>,
    resource_at:PollClock,
    guard_notified:bool,
    media_enabled: smtc::Poller,
    /// [二开] 系统监控采样：是否需要采样，以及采样结果。
    perf_enabled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    perf_rx: std::sync::mpsc::Receiver<daozai::perf::Sample>,
    placed: bool,
    placement_at: PollClock,
    placement_scale: f32,
    /// 上次定位时的目标屏幕与水平位置；变化后立即重新定位，不等下一次轮询。
    placement_key: (String, i32, daozai::model::Dock),
    win_x: f32,
    sys: (Option<u8>, bool, PollClock),
    #[cfg(windows)]
    system_state: daozai::system::Snapshot,
    #[cfg(windows)]
    system_ready: bool,
    #[cfg(windows)]
    system_rx: std::sync::mpsc::Receiver<daozai::system::Observation>,
    fullscreen: Option<daozai::display_layout::Bounds>,
    input_state:daozai::input::Monitor,
    #[cfg(windows)]
    input_keys:Option<daozai::input::Shortcuts>,
    #[cfg(windows)]
    incoming: Option<daozai::system::Notifications>,
    #[cfg(windows)]
    wechat: Option<daozai::wechat::Listener>,
    #[cfg(windows)]
    wechat_retry: Option<Instant>,
    #[cfg(windows)]
    opening_messenger:Option<(app::Unread,Instant)>,
    /// 后台线程正在通过托盘按钮唤起微信。
    #[cfg(windows)]
    tray_opening:Option<(app::Unread,std::sync::mpsc::Receiver<Result<(),String>>)>,
    #[cfg(windows)]
    hidden: bool,
    /// 毛玻璃皮肤的背景亮度采样（仅毛玻璃皮肤运行）。
    #[cfg(windows)]
    backdrop: Option<daozai::backdrop::Sampler>,
    #[cfg(windows)]
    native: Option<daozai::native::Window>,
    #[cfg(windows)]
    tray: Option<daozai::tray::Tray>,
    #[cfg(windows)]
    screenshot: Option<daozai::screenshot::Capture>,
    #[cfg(windows)]
    screenshot_notices: Vec<(String, String)>,
    /// 已交给托盘线程注册的截图快捷键（截图页关闭时为 Off）。
    #[cfg(windows)]
    screenshot_hotkey_applied: daozai::tray::ScreenshotHotkey,
    /// 后台删除截图的结果通道。
    #[cfg(windows)]
    screenshot_deletes: (std::sync::mpsc::Sender<(std::path::PathBuf, Result<bool, String>)>, std::sync::mpsc::Receiver<(std::path::PathBuf, Result<bool, String>)>),
    #[cfg(windows)]
    screenshot_cleanups: (std::sync::mpsc::Sender<(std::path::PathBuf, daozai::screenshot::cleanup::Report)>, std::sync::mpsc::Receiver<(std::path::PathBuf, daozai::screenshot::cleanup::Report)>),
    #[cfg(windows)]
    autostart: bool,
    /// v0.5.4：蓝牙音频设备（后台线程推送）与音量回声的静默窗口。
    #[cfg(windows)]
    bt_rx: Option<daozai::bt::Service>,
    bt: Vec<daozai::bt::Device>,
    bt_ready: bool,
    volume_quiet: PollClock,
    /// v0.5.5：邮件收信服务（工作线程），以及上次同步给它的账号/开关快照。
    mail: daozai::mail::Service,
    mail_sig: (bool, u32, Vec<daozai::mail::Account>),
    /// v0.5.6：日程（CalDAV）服务与上次下发的配置。
    cal: daozai::calendar::Service,
    cal_sig: (Vec<daozai::calendar::Config>, bool),
    quota: daozai::quota::Service,
    quota_sig: Option<(bool,Vec<daozai::quota::Account>)>,
    quota_at: PollClock,
}

impl Shell {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        diagnostics::graphics(cc);
        diagnostics::startup("加载本地配置");
        let mut app = App::new(&cc.egui_ctx, Options::default());
        // 岛的大小只由设置决定：关掉 egui 自带的 Ctrl +/-/0 缩放（它会同时缩放岛和所有窗口）。
        cc.egui_ctx.options_mut(|o|o.zoom_with_keyboard=false);
        #[cfg(feature="record")] let quota_demo=std::env::var("DAOZAI_QUOTA_DEMO").is_ok();
        #[cfg(not(feature="record"))] let quota_demo=false;
        diagnostics::startup("初始化额度配置");
        if !quota_demo{app.quota_initialize();}
        diagnostics::startup("启动剪贴板记录");
        {let ctx=cc.egui_ctx.clone();daozai::clipboard::watch(app.clipboard.clone(),move||ctx.request_repaint());}
        if std::env::args().any(|arg|arg=="--settings"){app.open_settings();}
        if std::env::args().any(|arg|arg=="--calendar"){app.open_calendar(None);}
        #[cfg(feature="record")]
        if std::env::var("DAOZAI_MAIL_DEMO").is_ok(){app.mail_demo();}
        #[cfg(feature="record")]
        if std::env::var("DAOZAI_CAL_DEMO").is_ok(){app.calendar_demo();}
        #[cfg(feature="record")]
        if let Ok(mode)=std::env::var("DAOZAI_QUOTA_DEMO"){app.quota_demo(&mode);}
        diagnostics::startup("初始化媒体和托盘");
        let media = smtc::shared();
        let media_sources=std::sync::Arc::new(std::sync::Mutex::new(smtc::SourceState{preferred:app.settings.music_source.clone(),..Default::default()}));
        let media_enabled=smtc::spawn_poller_with_sources(media.clone(),cc.egui_ctx.clone(),media_sources.clone());
        media_enabled.store(app.settings.visible_pages[0],std::sync::atomic::Ordering::Relaxed);
        let perf_enabled=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(app.perf_wanted()));
        let perf_rx=daozai::perf::monitor(perf_enabled.clone());
        #[cfg(windows)]
        let autostart = daozai::tray::autostart_enabled();
        #[cfg(windows)]
        #[cfg(windows)]
        let screenshot_hotkey = screenshot_hotkey(&app);
        #[cfg(windows)]
        let tray = daozai::tray::Tray::start(daozai::tray::State {
            pet: app.settings.pet,
            minimal: app.settings.minimal,
            autostart,
            screenshot: app.settings.visible_pages[app::SCREENSHOT_PAGE],
        }, screenshot_hotkey);
        diagnostics::startup("初始化通知监听");
        #[cfg(windows)]
        let incoming=if app.settings.read_notifications {match daozai::system::connect(cc.egui_ctx.clone(),app.settings.qq_only){Ok(rx)=>Some(rx),Err(e)=>{app.listener_status=format!("Windows 无法读取通知：{}",e.code());None}}}else{None};
        // 音频、网络与输入法查询由后台完成，避免首帧等待系统服务。
        diagnostics::startup("创建后台采样与窗口");
        let initial_input=None;
        #[cfg(windows)] let system_state=daozai::system::Snapshot::default();
        #[cfg(windows)] let system_rx=daozai::system::observe(cc.egui_ctx.clone(),system_state.clone(),initial_input);
        #[cfg(windows)]
        let native = daozai::native::Window::new(cc);
        // 岛体大小只作用于主窗口，在首帧之前生效，避免启动时先按 100% 闪一下。
        // [二开] 先读出显示器，首帧就按所在屏幕的上限显示，不先放大再缩回。
        #[cfg(windows)] { app.displays=daozai::display_layout::connected(); }
        #[cfg(windows)] eframe::set_root_viewport_scale(limited_island_scale(&mut app,native.as_ref()));
        Self {
            app,
            t0: Instant::now(),
            #[cfg(windows)]
            frame_at: Instant::now(),
            #[cfg(windows)]
            vblank: false,
            media,
            media_sources,
            seek_rx: None,
            media_control:None,
            _resource_monitor:daozai::resources::Monitor::start(daozai::model::config_dir().join("diagnostics")),
            resource_at:PollClock::default(),
            guard_notified:false,
            media_enabled,
            perf_enabled,
            perf_rx,
            placed: false,
            placement_at: PollClock::default(),
            placement_scale: 0.0,
            placement_key: (String::new(), 0, daozai::model::Dock::Top),
            win_x: 0.0,
            sys: (None, false, PollClock::default()),
            #[cfg(windows)]
            system_state,
            #[cfg(windows)] system_ready:false,
            #[cfg(windows)] system_rx,
            fullscreen:None,
            input_state:daozai::input::Monitor::new(initial_input),
            #[cfg(windows)] input_keys:daozai::input::Shortcuts::start(),
            #[cfg(windows)] incoming,
            #[cfg(windows)] wechat:None,
            #[cfg(windows)] wechat_retry:None,
            #[cfg(windows)] opening_messenger:None,
            #[cfg(windows)] tray_opening:None,
            #[cfg(windows)] hidden:false,
            #[cfg(windows)] backdrop:None,
            #[cfg(windows)]
            native,
            #[cfg(windows)]
            tray,
            #[cfg(windows)]
            screenshot: None,
            #[cfg(windows)]
            screenshot_notices: Vec::new(),
            #[cfg(windows)]
            screenshot_hotkey_applied: screenshot_hotkey,
            #[cfg(windows)]
            screenshot_deletes: std::sync::mpsc::channel(),
            #[cfg(windows)]
            screenshot_cleanups: std::sync::mpsc::channel(),
            #[cfg(windows)]
            autostart,
            #[cfg(windows)]
            bt_rx: None,
            bt: Vec::new(),
            bt_ready: false,
            volume_quiet: PollClock::default(),
            mail: daozai::mail::Service::start(),
            mail_sig: (false, 0, Vec::new()),
            cal: daozai::calendar::Service::start(),
            cal_sig: (Vec::new(), true),
            quota: daozai::quota::Service::start(), quota_sig: None, quota_at: PollClock::default(),
        }
    }

    #[cfg(windows)]
    fn poll_tray(&mut self, ctx: &egui::Context) {
        use daozai::tray::{self, Event};
        let events = self.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
        for e in events {
            match e {
                Event::StartScreenshot => self.begin_screenshot(ctx),
                // 注册结果只显示在设置 → 截图里，不在每次启动时弹通知。
                Event::ScreenshotHotkeyChanged(status) => {
                    self.app.set_screenshot_hotkey_status(if status.registered {status.hotkey.label()} else {""}, status.message());
                }
                Event::OpenSettings=>self.app.open_settings(),
                Event::OpenCalendar=>self.app.open_calendar(None),
                Event::TogglePet => {
                    self.app.set_pet(!self.app.settings.pet);
                    self.app.say(if self.app.settings.pet { "吉祥物已打开" } else { "吉祥物已关闭" });
                }
                Event::ToggleMinimal => {
                    self.app.set_minimal(!self.app.settings.minimal);
                    self.app.say(if self.app.settings.minimal { "极简刘海已打开" } else { "极简刘海已关闭" });
                }
                Event::ToggleAutostart => {
                    let want = !self.autostart;
                    match tray::set_autostart(want) {
                        Ok(()) => {
                            self.autostart = want;
                            self.app.say(if want { "已设为开机启动" } else { "已取消开机启动" });
                        }
                        Err(e) => self.app.say(e),
                    }
                }
            }
        }
        if let Some(t) = &self.tray {
            t.sync(tray::State { pet: self.app.settings.pet, minimal: self.app.settings.minimal, autostart: self.autostart, screenshot: self.app.settings.visible_pages[app::SCREENSHOT_PAGE] });
            let hotkey = screenshot_hotkey(&self.app);
            if hotkey != self.screenshot_hotkey_applied {
                t.set_screenshot_hotkey(hotkey);
                self.screenshot_hotkey_applied = hotkey;
            }
        }
    }

    #[cfg(windows)]
    fn begin_screenshot(&mut self, ctx: &egui::Context) {
        if self.app.is_screenshot_capturing() || !self.app.settings.visible_pages[app::SCREENSHOT_PAGE] { return; }
        // 还有保存失败的截图：先让用户处理（重试、另选目录、复制或放弃），不开始新的框选。
        if self.screenshot.as_ref().is_some_and(|capture| capture.has_failed()) { self.app.show_screenshot_failure(); return; }
        let Some(hwnd) = self.native.as_ref().map(|window| window.hwnd()) else {
            self.screenshot_notices.push(("无法开始截图".into(), "岛窗口尚未就绪，请稍后重试".into()));
            return;
        };
        if !self.app.begin_screenshot() { return; }
        if let Some(native) = &mut self.native { native.set_screenshot_capturing(true); }
        let result = (|| {
            if self.screenshot.is_none() {
                self.screenshot = Some(daozai::screenshot::Capture::new(ctx.clone())?);
            }
            let root=daozai::screenshot::store::resolve_root(&self.app.settings.screenshot_dir);
            self.screenshot.as_mut().unwrap().begin(hwnd,root)
        })();
        if let Err(error) = result {
            self.end_screenshot();
            self.screenshot_notices.push(("无法开始截图".into(), error));
        }
        ctx.request_repaint();
    }

    #[cfg(windows)]
    fn end_screenshot(&mut self) {
        self.app.end_screenshot();
        if let Some(native) = &mut self.native { native.set_screenshot_capturing(false); }
    }

    #[cfg(windows)]
    /// 岛的大小（上游 `island_scale`）。[二开] 顶部停靠时再按所在屏幕限制，保证右侧通知区不超出屏幕；
    /// 同时记下这块屏幕最多能放到多大，供设置页提示。
    fn island_scale(&mut self) -> f32 {
        limited_island_scale(&mut self.app,self.native.as_ref())
    }

    #[cfg(windows)]
    fn poll_screenshot(&mut self, ctx: &egui::Context) {
        use daozai::screenshot::CaptureEvent;
        let events = self.screenshot.as_mut().map(|capture| capture.poll()).unwrap_or_default();
        for event in events {
            match event {
                CaptureEvent::SelectionFinished | CaptureEvent::Cancelled => self.end_screenshot(),
                CaptureEvent::Failed(error) => {
                    self.end_screenshot();
                    self.screenshot_notices.push(("截图失败".into(), error));
                }
                CaptureEvent::Saved { path, images, seq, .. } => {
                    // 重试成功：先清掉失败状态，预览按正常的 8 秒显示保存好的图。
                    if self.screenshot.as_ref().is_some_and(|capture| !capture.has_failed()) { self.app.clear_screenshot_failure(false); }
                    self.app.screenshot_saved(ctx, &path, images, seq);
                }
                CaptureEvent::SaveFailed { error, images, pending } => {
                    self.app.screenshot_save_failed(ctx, error.clone(), images, pending);
                    self.screenshot_notices.push(("截图未能保存".into(), error));
                }
                CaptureEvent::Copied { result, seq } => self.app.screenshot_copied(result, seq),
            }
        }
        for (path, result) in self.screenshot_deletes.1.try_iter().collect::<Vec<_>>() { self.app.screenshot_deleted(&path, result); }
        for (root, report) in self.screenshot_cleanups.1.try_iter().collect::<Vec<_>>() { self.app.screenshot_cleanup_finished(&root, Ok(report)); }
    }

    #[cfg(windows)]
    fn show_screenshot_notices(&mut self) {
        if self.app.is_screenshot_capturing() { return; }
        for (title, body) in self.screenshot_notices.drain(..) {
            self.app.say(&body);
            if let Some(tray) = &self.tray { tray.notify(&title, &body, false); }
        }
    }

    fn env(&mut self, ctx: &egui::Context) -> Env {
        let (clock, clock_ms, today, date) = local_now();
        // 电量变化很慢，每 5 秒读一次就够
        if self.sys.2.ready(Duration::from_secs(5)) {
            let (b, c) = read_power();
            if self.app.settings.show_battery && self.sys.0.is_some() && self.sys.1!=c && self.app.settings.system_hud {self.app.alert(if c {"电源已连接"}else{"已切换电池供电"},b.map(|v|format!("当前电量 {v}%")).unwrap_or_else(||"桌面电源状态已更新".into()),5,false);}
            if self.app.settings.show_battery && b.is_some_and(|v|v<=20) && !c && self.sys.0.is_some_and(|v|v>20) {self.app.alert("电量偏低",format!("剩余 {}% · 请连接电源",b.unwrap()),5,true);}
            self.sys = (b, c, PollClock::now());
        }
        let ppp = ctx.pixels_per_point();
        let origin = ctx.input(|i| i.viewport().outer_rect).map(|r| r.min).unwrap_or(Pos2::new(self.win_x, 0.0));
        #[cfg(windows)]
        let origin=self.native.as_ref().and_then(|w|w.logical_origin(ppp)).unwrap_or(origin);
        // [二开] 框选截图期间不把光标交给岛（不展开、不悬停）。
        let cursor = if self.app.is_screenshot_capturing() { None } else {
            cursor_logical(ppp).map(|(x, y)| Pos2::new(x - origin.x, y - origin.y))
        };
        // 所在屏幕换算到窗口逻辑坐标，供通知详情等浮层避开屏幕边缘。
        #[cfg(windows)]
        let screen=daozai::display_layout::selected(&self.app.displays,&self.app.settings.display_id).map(|d|{
            let b=d.bounds;
            egui::Rect::from_min_max(Pos2::new(b.left as f32/ppp-origin.x,b.top as f32/ppp-origin.y),Pos2::new(b.right as f32/ppp-origin.x,b.bottom as f32/ppp-origin.y))
        });
        #[cfg(not(windows))]
        let screen=None;
        #[cfg(windows)]
        let (backdrop,glass_blur)=(self.backdrop.as_ref().and_then(|b|b.color()),self.native.as_ref().is_some_and(|w|w.blur_active()));
        #[cfg(not(windows))]
        let (backdrop,glass_blur)=(None,false);
        Env {
            t: self.t0.elapsed().as_secs_f64(),
            clock,
            clock_ms,
            today,
            date,
            battery: self.sys.0,
            charging: self.sys.1,
            network: Some(self.system_state.network),
            cursor,
            cursor_px: cursor_screen_px(),
            idle_seconds: {
                #[cfg(windows)] {Some(daozai::system::idle_seconds())}
                #[cfg(not(windows))] {None}
            },
            browser_at_top: {
                #[cfg(windows)] {if self.app.settings.browser_minimal {self.native.as_mut().and_then(|native|native.browser_at_top(&self.app.settings))}else{None}}
                #[cfg(not(windows))] {None}
            },
            media: self.media.lock().map(|m| m.clone()).unwrap_or_default(),
            media_sources: self.media_sources.lock().map(|sources|sources.available.clone()).unwrap_or_default(),
            volume: self.system_state.volume,
            bt: self.bt.clone(),
            bt_ready: self.bt_ready,
            screen,
            backdrop,
            glass_blur,
            opaque_surface: {
                #[cfg(windows)] {self.native.as_ref().is_some_and(|w|w.opaque_surface())}
                #[cfg(not(windows))] {false}
            },
        }
    }
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self,_ctx:&egui::Context,input:&mut egui::RawInput) {
        if input.viewport_id==egui::ViewportId::ROOT {self.app.filter_todo_input(input);}
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.resource_at.ready(Duration::from_secs(30)){
            let (count,bytes)={let textures=ctx.tex_manager();let textures=textures.read();(textures.num_allocated(),textures.allocated().map(|(_,info)|info.bytes_used()).sum())};
            daozai::resources::TEXTURES.store(count,std::sync::atomic::Ordering::Relaxed);
            daozai::resources::TEXTURE_BYTES.store(bytes,std::sync::atomic::Ordering::Relaxed);
            daozai::resources::GALLEYS.store(ctx.fonts(|fonts|fonts.num_galleys_in_cache()),std::sync::atomic::Ordering::Relaxed);
            self.resource_at=PollClock::now();
        }
        let guarded=daozai::resources::GUARD.tripped();
        if guarded && !self.guard_notified {
            // 资源保护熔断：停止音乐会话轮询（含封面、网易云日志）与歌词查询，保住用户电脑，重启后恢复。
            self.guard_notified=true;self.app.opts.fetch_lyrics=false;
            self.app.alert("岛仔已暂停音乐功能","检测到资源占用异常，已暂停读取音乐信息和歌词。重启岛仔即可恢复；诊断记录在数据目录的 diagnostics 文件夹。",0,false);
        }
        self.media_enabled.store(self.app.settings.visible_pages[0] && !guarded,std::sync::atomic::Ordering::Relaxed);
        // [二开] 系统监控的结果在正常刷新时取走，不为它额外唤醒窗口。
        self.perf_enabled.store(self.app.perf_wanted(),std::sync::atomic::Ordering::Relaxed);
        while let Ok(sample)=self.perf_rx.try_recv(){self.app.push_perf(sample);}
        // [二开] 音乐来源选择。
        if let Ok(mut sources)=self.media_sources.lock(){sources.preferred.clone_from(&self.app.settings.music_source);}
        // 设置里改了岛体大小：下一帧起主窗口按新倍率栅格化，定位逻辑随像素比变化同步调整画布。
        #[cfg(windows)] { let scale=self.island_scale(); eframe::set_root_viewport_scale(scale); }
        #[cfg(windows)]
        {
            // 岛在形变时跟随系统合成节奏出帧（DwmFlush 等到下一次合成，不像垂直同步那样在部分 Intel 驱动上忙等），
            // 每次屏幕刷新恰好一帧，动画不再忽快忽慢；静止时仍用帧间隔限制刷新。
            let synced=self.vblank && unsafe{windows::Win32::Graphics::Dwm::DwmFlush()}.is_ok();
            if !synced {
                let delay=Duration::from_secs_f64(1.0/60.0).saturating_sub(self.frame_at.elapsed());
                if !delay.is_zero(){std::thread::sleep(delay);}
            }
            self.frame_at=Instant::now();
        }
        #[cfg(windows)]
        let foreground_changed=daozai::native::take_foreground_change();
        #[cfg(windows)]
        {
            // [二开] 先消费遮罩关闭/归还焦点产生的事件，再解除截图状态。
            // 否则 end_screenshot 刚恢复的悬停会被这条旧通知重新锁住。
            if foreground_changed && !self.app.is_screenshot_capturing() {
                // 切到别的程序：收起，并在光标离开前不再自动展开
                self.app.foreground_changed();
            }
            self.poll_screenshot(ctx);
            self.poll_tray(ctx);
            self.show_screenshot_notices();
        }
        #[cfg(windows)]
        let placement_key=(self.app.settings.display_id.clone(),self.app.settings.island_offset,self.app.settings.dock);
        #[cfg(windows)]
        if !self.app.is_screenshot_capturing() && (!self.placed || self.placement_scale!=ctx.pixels_per_point() || self.placement_key!=placement_key || self.placement_at.ready(Duration::from_secs(1))) {
            self.placement_at=PollClock::now();
            self.placement_scale=ctx.pixels_per_point();
            self.placement_key=placement_key;
            self.app.displays=daozai::display_layout::connected();
            let display=daozai::display_layout::selected(&self.app.displays,&self.app.settings.display_id);
            let offset=self.app.settings.island_offset_ratio();
            if display.is_some_and(|d|self.native.as_ref().is_some_and(|w|w.place_on_display(self.placement_scale,d.bounds,offset,self.app.settings.dock))) {
                if !self.placed {diagnostics::startup("目标屏幕物理坐标定位完成，已请求显示");}
                self.placed=true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            } else if self.t0.elapsed()>=Duration::from_secs(2) {
                // Do not leave a hidden startup window forever when monitor discovery fails.
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
        }
        #[cfg(not(windows))]
        if !self.placed {
            if let Some(mon)=ctx.input(|i|i.viewport().monitor_size) {
                self.placed=true;self.win_x=((mon.x-app::WIN_W)/2.0).round();
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(self.win_x,0.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
        }
        #[cfg(windows)]
        {
            while let Ok(observation)=self.system_rx.try_recv(){
                let next=observation.input;
                let manual=next.is_some_and(|state|self.input_keys.as_ref().is_some_and(|keys|keys.allows(state.context)));
                if let Some(label)=self.input_state.observe(next,manual){
                    if let Some(keys)=&self.input_keys{keys.clear();}
                    if self.app.settings.system_hud{self.app.alert("键盘输入语言",label,5,false);}
                }
                let new=observation.system;
                // 切换输出设备时，系统会恢复该设备的音量；等待它稳定后再提示调节。
                if new.audio_endpoint!=self.system_state.audio_endpoint {self.volume_quiet=PollClock::now();}
                if self.system_ready && self.app.settings.system_hud {
                    for (title,body) in new.changes(&self.system_state) {
                        // 拖动音量条刚改过音量时，系统回声不再单独弹一条。
                        if title=="系统音量" && !self.volume_quiet.ready(Duration::from_millis(900)) { continue; }
                        self.app.alert(title,body,5,false);
                    }
                }
                self.system_state=new;
                self.system_ready=true;
                self.fullscreen=observation.fullscreen;
            }
            // [二开] 用户主动截图后的预览允许临时显示，结束后恢复原有的全屏隐藏。
            self.hidden=!self.app.screenshot_preview_active() && daozai::display_layout::hide_for_fullscreen(self.app.settings.hide_fullscreen,self.fullscreen,daozai::display_layout::selected(&self.app.displays,&self.app.settings.display_id).map(|d|d.bounds));
            // 毛玻璃：在岛体左右两侧和画布底边（都在窗口区域之外）取样，估计岛背后的明暗。
            if self.app.settings.skin.is_glass() && !self.hidden {
                let sampler=self.backdrop.get_or_insert_with(daozai::backdrop::Sampler::start);
                let ppp=ctx.pixels_per_point();
                if let Some(origin)=self.native.as_ref().and_then(|w|w.logical_origin(ppp)) {
                    let points=self.app.backdrop_points();
                    sampler.set_points(points.iter().map(|&(x,y)|(((origin.x+x)*ppp).round() as i32,((origin.y+y)*ppp).round() as i32)).collect());
                }
            } else {
                self.backdrop=None;
            }
            if self.app.settings.bluetooth_notifications {
                if self.bt_rx.is_none() {self.bt_rx=Some(daozai::bt::spawn());}
            } else {
                self.bt_rx=None;
                self.bt.clear();
                self.bt_ready=false;
            }
            if let Some(service)=&self.bt_rx {
                while let Ok(found)=service.rx.try_recv(){ self.bt=found; self.bt_ready=true; }
            }
            let wechat_enabled=self.app.settings.wechat_notifications && self.app.settings.notifications;
            if self.wechat.as_ref().is_some_and(|listener|!listener.registered()){self.wechat=None;}
            if !wechat_enabled {
                self.wechat=None;
                self.wechat_retry=None;
                // 微信开关开着却被总开关挡住时说清原因，否则用户只会看到「开了也不提醒」。
                if self.app.settings.wechat_notifications {
                    self.app.wechat_status="未在监听 · 提醒总开关已关闭".into();
                }else{self.app.wechat_status.clear();}
            }else if self.wechat.is_none() && self.wechat_retry.is_none_or(|at|at.elapsed()>=Duration::from_secs(10)){
                match daozai::wechat::Listener::new(ctx.clone()){
                    Ok(listener)=>{
                        self.wechat=Some(listener);
                        self.wechat_retry=None;
                        self.app.wechat_status="正在监听 · 微信任务栏闪动时提醒".into();
                    }
                    Err(error)=>{
                        self.wechat_retry=Some(Instant::now());
                        self.app.wechat_status=format!("{error} · 10 秒后重试");
                    }
                }
            }
            let previous_pending=self.app.pending_messengers.len();
            for (pid,window) in self.wechat.as_ref().map(|listener|listener.take()).unwrap_or_default(){daozai::wechat::trace(format!("岛上显示微信未读 账号 {pid}"));self.app.receive_wechat_reminder_from(pid,window);}
            if let Some(rx)=&self.incoming {
                while let Ok(event)=rx.try_recv(){match event {daozai::system::Incoming::Revoked=>{self.app.settings.read_notifications=false;if let Err(error)=self.app.settings.save(){self.app.listener_status=format!("通知权限已撤销，但设置保存失败：{error}");}},daozai::system::Incoming::Status(s)=>self.app.listener_status=s,daozai::system::Incoming::Message(a,id,b)=>self.app.receive_notification(a,id,b)}}
            }
            if foreground_changed || self.app.pending_messengers.len()!=previous_pending {
                // 在微信 / QQ 里打开了某个账号的窗口：清掉这个账号的未读。
                let mut sources:Vec<app::Messenger>=self.app.pending_messengers.iter().map(|u|u.source).collect();sources.dedup();
                match daozai::wechat::foreground_client(&sources){
                    Some((source,pid))=>{
                        if self.app.pending_messengers.iter().any(|u|u.source==source){daozai::wechat::trace(format!("岛上清除 {} 账号 {pid}（前台切换={foreground_changed}）",source.name()));}
                        self.app.viewed_client(source,pid);
                    }
                    None=>if foreground_changed && !sources.is_empty(){daozai::wechat::trace(format!("前台切换但不是消息客户端主窗口：{}；岛上未读 {:?}",daozai::wechat::describe_foreground(),self.app.pending_messengers.iter().map(|u|(u.source.name(),u.pid)).collect::<Vec<_>>()));},
                }
            }
            if let Some((unread,rx))=&self.tray_opening {
                let unread=*unread;
                match rx.try_recv(){
                    Ok(Ok(()))=>{self.tray_opening=None;self.opening_messenger=Some((unread,Instant::now()));ctx.request_repaint_after(Duration::from_secs(4));}
                    Ok(Err(error))=>{self.tray_opening=None;self.app.say(error);}
                    Err(std::sync::mpsc::TryRecvError::Disconnected)=>{self.tray_opening=None;self.app.say("未能唤起微信，请从托盘打开");}
                    Err(std::sync::mpsc::TryRecvError::Empty)=>{}
                }
            }
            if let Some((unread,started))=self.opening_messenger {
                if !self.app.pending_messengers.contains(&unread){self.opening_messenger=None;}
                else if started.elapsed()>=Duration::from_secs(4){
                    self.opening_messenger=None;
                    match daozai::wechat::foreground_client(&[unread.source]){
                        Some((source,pid)) if unread.pid==0||unread.pid==pid=>self.app.viewed_client(source,pid),
                        _=>self.app.say(format!("{}尚未切到前台，可点图标重试",unread.source.name())),
                    }
                }
            }
        }
        if let Some(rx)=&self.seek_rx {
            if let Some(success)=match rx.try_recv(){Ok(success)=>Some(success),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some(false),Err(_)=>None}{
                self.seek_rx=None;
                if !success{self.app.say("播放器未完成跳转，请打开客户端后重试");}
            }
        }
        let env = self.env(ctx);
        // v0.5.5 邮件：开关 / 间隔 / 账号清单变了就重新对齐收信线程，再把事件交给界面。
        let sig=(self.app.settings.mail_enabled,self.app.settings.mail_interval,self.app.mail_accounts().to_vec());
        if sig!=self.mail_sig{
            let accounts:&[daozai::mail::Account]=if sig.0{ &sig.2 }else{ &[] };
            self.mail.sync(accounts,sig.1);
            self.mail_sig=sig;
        }
        while let Some(ev)=self.mail.try_recv(){self.app.mail_event_at(ev,env.t);}
        // 日程连接或自动同步开关变化时下发给工作线程。
        // 录制/截图演示用的是假账号，别让真服务去连（会立刻失败、把状态改成红色）。
        #[cfg(feature="record")]
        let cal_demo=std::env::var("DAOZAI_CAL_DEMO").is_ok();
        #[cfg(not(feature="record"))]
        let cal_demo=false;
        let cal=if cal_demo{Vec::new()}else{self.app.calendar_configs()};
        let auto_sync=self.app.settings.calendar_auto_sync;
        if (&cal,auto_sync)!=(&self.cal_sig.0,self.cal_sig.1){
            self.cal.configure(cal.clone(),auto_sync);
            self.cal_sig=(cal,auto_sync);
        }
        while let Some(ev)=self.cal.try_recv(){self.app.calendar_event(ev);}
        #[cfg(feature="record")] let quota_demo=std::env::var("DAOZAI_QUOTA_DEMO").is_ok();
        #[cfg(not(feature="record"))] let quota_demo=false;
        if !quota_demo {
            let config=self.app.quota_config();let sig=(config.enabled,config.accounts.iter().cloned().map(|mut a|{a.alias.clear();a.pinned=false;a}).collect::<Vec<_>>());
            if self.quota_sig.as_ref()!=Some(&sig) || self.quota_at.ready(Duration::from_secs(180)){
                let accounts:Vec<_>=sig.1.iter().filter(|a|sig.0 && a.enabled).cloned().collect();
                if self.quota.refresh(accounts.clone()){self.app.quota_pending(&accounts);self.quota_sig=Some(sig);self.quota_at=PollClock::now();}
            }
            while let Some(ev)=self.quota.try_recv(self.app.quota_config()){self.app.quota_event(ev);}
        }
        let mut out = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                // 左右停靠时画布是竖向的 SIDE_W × SIDE_H。
                let size=if self.app.settings.dock.is_side() {egui::vec2(daozai::side_dock::SIDE_W,daozai::side_dock::SIDE_H)} else {egui::vec2(app::WIN_W,app::WIN_H)};
                let win = egui::Rect::from_min_size(ui.max_rect().min,size);
                out = Some(self.app.frame(ui, win, &env));
            });
        let Some(out) = out else { return };

        #[cfg(windows)]
        if let Some(native) = &mut self.native {
            let r = |r: egui::Rect| (r.left(), r.top(), r.width(), r.height());
            // 保留主窗口的事件循环，避免全屏隐藏后设置窗口无法关闭或重新打开。
            let region=if self.hidden {(0.0,0.0,0.0,0.0)} else {r(out.region)};
            let hit=if self.hidden {(0.0,0.0,0.0,0.0)} else {r(out.hit)};
            native.update(region, hit, if self.hidden{None}else{out.notice_hit.map(r)},if self.hidden{None}else{out.file_drop_zone.map(r)},if self.hidden{None}else{out.glass.as_deref()},ctx.pixels_per_point(), out.editing, !self.hidden && out.expanded, out.morphing && !self.hidden);
        }
        for cmd in out.cmds {
            match cmd {
                Cmd::Media(t) => {
                    // [二开] 控制当前选定的音乐来源。
                    let Some(source)=self.app.media_control_source().map(str::to_owned) else{continue;};
                    if self.media_control.is_none(){self.media_control=smtc::ControlWorker::start(ctx.clone());}
                    match self.media_control.as_ref().ok_or(()).and_then(|worker|worker.submit(t,source)){
                        Ok(Some(rx))=>self.seek_rx=Some(rx),Ok(None)=>{},Err(())=>self.app.say("播放器正在响应，请稍后重试"),
                    }
                }
                Cmd::ViewMessenger(unread)=>{
                    #[cfg(windows)] match daozai::wechat::open_unread(unread){
                        Ok(())=>{
                            match daozai::wechat::foreground_client(&[unread.source]){
                                Some((source,pid)) if unread.pid==0||unread.pid==pid=>self.app.viewed_client(source,pid),
                                _=>{self.opening_messenger=Some((unread,Instant::now()));ctx.request_repaint_after(Duration::from_secs(4));}
                            }
                        },
                        Err(_) if self.app.settings.wechat_tray_open && unread.source==app::Messenger::Wechat && self.tray_opening.is_none()=>{
                            match daozai::wechat::wechat_in_tray(unread){
                                Ok(())=>{
                                    // 缩在托盘：后台线程按下该账号的托盘按钮，不阻塞界面。
                                    let (tx,rx)=std::sync::mpsc::channel();let repaint=ctx.clone();
                                    std::thread::spawn(move||{let _=tx.send(daozai::wechat::open_wechat_from_tray(unread));repaint.request_repaint();});
                                    self.tray_opening=Some((unread,rx));
                                }
                                Err(error)=>self.app.say(error),
                            }
                        }
                        Err(error)=>self.app.say(error),
                    }
                }
                Cmd::Open(p) => {if let Err(e)=open_path(&p){self.app.say(e);}},
                Cmd::OpenUrl(url)=>{
                    if let Some(url)=daozai::mail::web_url(&url) {
                        if open_path(std::path::Path::new(&url)).is_err(){self.app.say("无法打开默认浏览器，请检查 Windows 默认应用设置");}
                    }
                },
                Cmd::CalendarImport=>{
                    #[cfg(windows)] match daozai::system::pick_files_for("选择要导入的日历文件（.ics）",true){
                        Ok(files)=>if !files.is_empty(){
                            let read:Vec<(String,String)>=files.iter().map(|path|{
                                let name=path.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_default();
                                let text=std::fs::read(path).ok().filter(|raw|raw.len()<=20*1024*1024).map(|raw|String::from_utf8_lossy(&raw).into_owned()).unwrap_or_default();
                                (name,text)
                            }).collect();
                            let note=self.app.import_ics(&read);self.app.say(note);
                        },
                        Err(e)=>self.app.say(format!("无法选择文件：{}",e.code())),
                    }
                },
                Cmd::AddFiles=>{
                    #[cfg(windows)] match daozai::system::pick_files(){Ok(files)=>if !files.is_empty(){self.app.on_drop(files);self.app.show_page(3);},Err(e)=>self.app.say(format!("无法选择文件：{}",e.code()))}
                },
                Cmd::DragFile(p)=>{
                    #[cfg(windows)] if let Err(e)=daozai::system::drag_file(&p){self.app.say(format!("无法拖出文件：{}",e.code()));}
                    ctx.input_mut(|i| i.pointer=Default::default());
                },
                Cmd::DisconnectNotifications=>{#[cfg(windows)]{self.incoming=None;self.app.settings.read_notifications=false;self.app.listener_status=match self.app.settings.save(){Ok(())=>"已断开，不再读取 Windows 通知".into(),Err(error)=>format!("本次运行已断开通知，但设置保存失败：{error}")};}},
                Cmd::Reveal(p)=>{let _=std::process::Command::new("explorer.exe").arg(format!("/select,{}",p.display())).spawn();},
                Cmd::QuotaChooseFile=>{
                    #[cfg(windows)] match daozai::system::pick_files_for("选择 AI 账号的登录 JSON 文件",false){Ok(files)=>if let Some(path)=files.into_iter().next(){self.app.quota_set_source(path);},Err(_)=>self.app.say("无法选择登录文件")}
                },
                Cmd::QuotaRefresh=>{
                    if self.quota_at.ready(Duration::from_secs(15)) {
                        let config=self.app.quota_config();let accounts:Vec<_>=config.accounts.iter().filter(|a|config.enabled && a.enabled).cloned().collect();
                        if self.quota.refresh(accounts.clone()){self.app.quota_pending(&accounts);self.quota_at=PollClock::now();}
                    }else{self.app.say("请稍后再刷新");}
                },
                Cmd::QuotaConnected=>{self.quota_sig=None;},
                Cmd::ToggleAutostart=>{
                    #[cfg(windows)] {let want=!self.autostart;match daozai::tray::set_autostart(want){Ok(())=>self.autostart=want,Err(e)=>self.app.say(e)}}
                },
                Cmd::SetVolume(v)=>{
                    #[cfg(windows)] daozai::system::set_volume(v);
                    self.volume_quiet=PollClock::now();
                },
                Cmd::ToggleMute=>{
                    #[cfg(windows)] daozai::system::toggle_mute();
                    self.volume_quiet=PollClock::now();
                },
                Cmd::Copy(text)=>{ctx.copy_text(text);self.app.say("已复制");},
                Cmd::Notify(title,body)=>{
                    #[cfg(windows)] if let Some(tray)=&self.tray{tray.notify(&title,&body,self.app.settings.sound);}
                },
                cmd @ (Cmd::RequestNotifications|Cmd::RequestQqNotifications)=>{
                    #[cfg(windows)] {let previous=self.app.settings.clone();self.app.settings.qq_only=matches!(cmd,Cmd::RequestQqNotifications);self.app.settings.read_notifications=true;if let Err(error)=self.app.settings.save(){self.app.settings=previous;self.app.listener_status=format!("设置保存失败，未连接通知：{error}");}else{self.incoming=None;match daozai::system::connect(ctx.clone(),self.app.settings.qq_only){Ok(rx)=>{self.incoming=Some(rx);self.app.listener_status="正在请求 Windows 通知权限…".into();},Err(e)=>self.app.listener_status=format!("Windows 未允许读取通知：{}。需要相应的系统权限或应用身份。",e.code())}}}
                },
                Cmd::MailSync=>{
                    let enabled=self.app.settings.mail_enabled;
                    let accounts=if enabled{self.app.mail_accounts().to_vec()}else{Vec::new()};
                    self.mail.sync(&accounts,self.app.settings.mail_interval);
                    self.mail_sig=(enabled,self.app.settings.mail_interval,self.app.mail_accounts().to_vec());
                },
                Cmd::MailTest(account,password)=>self.mail.test(account,password),
                Cmd::MailManage(request)=>self.mail.manage(request),
                Cmd::CalendarTest(cfg,password)=>self.cal.test(cfg,password),
                Cmd::CalendarSync=>self.cal.sync_now(),
                Cmd::CalendarMonth(month)=>self.cal.view_month(month),
                Cmd::BeginScreenshot=>{
                    #[cfg(windows)] self.begin_screenshot(ctx);
                },
                Cmd::ScreenshotCopy(path)=>{
                    #[cfg(windows)] {
                        if self.screenshot.is_none() { self.screenshot = daozai::screenshot::Capture::new(ctx.clone()).ok(); }
                        match &self.screenshot { Some(capture)=>capture.copy_path(path), None=>self.app.say("无法启动截图复制") }
                    }
                },
                Cmd::ScreenshotDelete(path)=>{
                    // 移入回收站可能较慢（大文件、网络盘或系统询问），放到后台线程，结果下一帧交给图库。
                    #[cfg(windows)] {
                        let (tx,root,ctx)=(self.screenshot_deletes.0.clone(),self.app.screenshot_root(),ctx.clone());
                        let _=std::thread::Builder::new().name("daozai-screenshot-delete".into()).spawn(move||{
                            let result=match root {
                                Some(root)=>daozai::screenshot::store::recycle(&root,&path).map(|done|done==daozai::screenshot::store::Recycled::Done),
                                None=>Err("还没有设置截图保存位置".into()),
                            };
                            let _=tx.send((path,result));ctx.request_repaint();
                        });
                    }
                },
                Cmd::ScreenshotCleanup(request)=>{
                    #[cfg(windows)] {
                        let (tx,ctx) = (self.screenshot_cleanups.0.clone(),ctx.clone());
                        let root = request.root.clone();
                        if let Err(error) = std::thread::Builder::new().name("daozai-screenshot-cleanup".into()).spawn(move || {
                            let report = daozai::screenshot::cleanup::run(&request);
                            let _ = tx.send((request.root,report));ctx.request_repaint();
                        }) { self.app.screenshot_cleanup_finished(&root,Err(format!("无法开始清理：{error}"))); }
                    }
                },
                Cmd::ScreenshotChooseFolder=>{
                    #[cfg(windows)] match daozai::system::pick_folder("选择截图保存位置"){
                        Ok(Some(dir))=>{
                            self.app.set_screenshot_dir(dir);
                            // 保存失败后另选了目录：立即按新目录重试。
                            if let Some(capture)=self.screenshot.as_ref().filter(|capture|capture.has_failed()) {
                                capture.retry_save(daozai::screenshot::store::resolve_root(&self.app.settings.screenshot_dir));
                            }
                        },
                        Ok(None)=>{},
                        Err(e)=>self.app.say(format!("无法选择文件夹：{}",e.code())),
                    }
                },
                Cmd::ScreenshotRetrySave=>{
                    #[cfg(windows)] if let Some(capture)=&self.screenshot { capture.retry_save(daozai::screenshot::store::resolve_root(&self.app.settings.screenshot_dir)); }
                },
                Cmd::ScreenshotCopyFailed=>{
                    #[cfg(windows)] if let Some(capture)=&self.screenshot { capture.copy_failed(); }
                },
                Cmd::ScreenshotDiscardFailed=>{
                    #[cfg(windows)] if let Some(capture)=&self.screenshot { capture.discard_failed(); }
                    self.app.clear_screenshot_failure(true);
                    self.app.say("已放弃未保存的截图");
                },
                Cmd::CalendarForget=>{
                    if let Err(error)=daozai::calendar::forget_config(){self.app.say(&error);continue;}
                    if let Some(old)=self.app.forget_calendar(){daozai::calendar::secrets::delete(&old);}
                    let configs=self.app.calendar_configs();
                    self.cal.configure(configs.clone(),self.app.settings.calendar_auto_sync);
                    self.cal_sig=(configs,self.app.settings.calendar_auto_sync);
                },
                Cmd::Focus => if !self.app.is_screenshot_capturing() { ctx.send_viewport_cmd(egui::ViewportCommand::Focus); },
            }
        }


        #[cfg(windows)] let autostart = self.autostart;
        #[cfg(not(windows))] let autostart = false;
        self.app.settings_ui(ctx, autostart);
        if let Ok(mut sources)=self.media_sources.lock(){sources.preferred.clone_from(&self.app.settings.music_source);}
        self.app.mail_reader_ui(ctx);
        #[cfg(windows)] let repaint_after=if self.hidden{Duration::from_secs(1)}else{out.repaint_after};
        #[cfg(not(windows))] let repaint_after=out.repaint_after;
        // 形变中立即请求下一帧，由下一帧开头的 DwmFlush 对齐屏幕刷新。
        // [二开] 轮廓裁剪的兼容渲染每帧都要重设窗口区域，按屏幕刷新出帧反而更卡，这时仍用帧间隔限速。
        #[cfg(windows)] { self.vblank=out.morphing && !self.hidden && !self.native.as_ref().is_some_and(|w|w.opaque_surface()); }
        #[cfg(windows)] if self.vblank { ctx.request_repaint(); } else { schedule_repaint(ctx,repaint_after); }
        #[cfg(not(windows))] schedule_repaint(ctx,repaint_after);
    }
}

// ---------------- 系统信息 ----------------

/// 设置里的截图快捷键；截图页关闭时不注册。
#[cfg(windows)]
fn screenshot_hotkey(app: &App) -> daozai::tray::ScreenshotHotkey {
    if app.settings.visible_pages[app::SCREENSHOT_PAGE] { daozai::tray::ScreenshotHotkey::from_key(&app.settings.screenshot_hotkey) } else { daozai::tray::ScreenshotHotkey::Off }
}

fn schedule_repaint(ctx:&egui::Context,interval:Duration){
    // egui 会预减一帧；本程序自行调度刷新，补回后才能保持实际的等待间隔。
    let predicted=ctx.input(|i|Duration::from_secs_f32(i.predicted_dt));
    ctx.request_repaint_after(interval.saturating_add(predicted));
}

#[cfg(test)]
mod repaint_tests {
    use super::*;

    fn scheduled_delay(interval:Duration,immediate:bool)->Duration{
        let ctx=egui::Context::default();
        let mut delay=Duration::ZERO;
        for frame in 0..4 {
            let output=ctx.run(egui::RawInput{time:Some(frame as f64),predicted_dt:1.0/60.0,..Default::default()},|ctx|{
                if immediate{ctx.request_repaint();}
                schedule_repaint(ctx,interval);
            });
            delay=output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        delay
    }

    #[test]
    fn background_repaint_keeps_the_requested_frame_interval(){
        for fps in [60.0,30.0,20.0,10.0,1.0] {
            let interval=Duration::from_secs_f64(1.0/fps);
            let actual=scheduled_delay(interval,false);
            assert!(actual.abs_diff(interval)<Duration::from_micros(1),"目标 {fps} 帧不应被提前唤醒：{actual:?}");
        }
    }

    #[test]
    fn interaction_and_service_events_still_repaint_immediately(){
        assert_eq!(scheduled_delay(Duration::from_secs(1),true),Duration::ZERO);
    }
}

#[cfg(windows)]
fn local_now() -> (String, u16, String, String) {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    let wd = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    (
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond),
        st.wMilliseconds.min(999),
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay),
        format!("{}月{}日 {}", st.wMonth, st.wDay, wd[(st.wDayOfWeek as usize).min(6)]),
    )
}

#[cfg(not(windows))]
fn local_now() -> (String, u16, String, String) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs();
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    (format!("{h:02}:{m:02}:{s:02}"), now.subsec_millis() as u16, "1970-01-01".into(), "1月1日 周四".into())
}

#[cfg(windows)]
fn read_power() -> (Option<u8>, bool) {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut st) }.is_ok() {
        let pct = if st.BatteryLifePercent == 255 { None } else { Some(st.BatteryLifePercent) };
        (pct, st.ACLineStatus == 1)
    } else {
        (None, false)
    }
}

#[cfg(not(windows))]
fn read_power() -> (Option<u8>, bool) {
    (None, true)
}

#[cfg(windows)]
fn cursor_logical(ppp: f32) -> Option<(f32, f32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x as f32 / ppp, p.y as f32 / ppp))
}

/// 岛的大小（上游 `island_scale`）。[二开] 顶部停靠时再按所在屏幕限制，保证右侧通知区不超出屏幕；
/// 同时记下这块屏幕最多能放到多大，供设置页提示和拖动边缘时封顶。左右停靠不受此限制。
#[cfg(windows)]
fn limited_island_scale(app:&mut app::App,native:Option<&daozai::native::Window>)->f32 {
    let requested=app.settings.island_scale();
    if app.settings.dock.is_side() {app.ui_scale_max=daozai::model::ISLAND_SIZE_MAX as u16;return requested;}
    let Some(window)=native else{return requested};
    let system=window.dpi_scale();
    let bounds=daozai::display_layout::selected(&app.displays,&app.settings.display_id).map(|d|d.bounds);
    app.ui_scale_max=(daozai::display_layout::island_zoom(daozai::model::ISLAND_SIZE_MAX,bounds,system)*100.0).round() as u16;
    daozai::display_layout::island_zoom(app.settings.island_size,bounds,system)
}

/// 光标的屏幕物理像素坐标（拖动缩放岛时使用）。
#[cfg(windows)]
fn cursor_screen_px() -> Option<(f32, f32)> {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) }.ok()?;
    Some((p.x as f32, p.y as f32))
}

#[cfg(not(windows))]
fn cursor_screen_px() -> Option<(f32, f32)> { None }

#[cfg(not(windows))]
fn cursor_logical(_ppp: f32) -> Option<(f32, f32)> {
    None
}

#[cfg(windows)]
fn open_path(p: &std::path::Path)->Result<(),String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{ShellExecuteExW,SHOpenWithDialog,SHELLEXECUTEINFOW,OPENASINFO,SEE_MASK_FLAG_NO_UI,OAIF_EXEC};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let mut wide: Vec<u16> = p.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut info=SHELLEXECUTEINFOW{cbSize:std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,fMask:SEE_MASK_FLAG_NO_UI,lpVerb:windows::core::w!("open"),lpFile:PCWSTR(wide.as_ptr()),nShow:SW_SHOWNORMAL.0,..Default::default()};
    open_path_result(p,unsafe{ShellExecuteExW(&mut info)},||unsafe{
        SHOpenWithDialog(None,&OPENASINFO{pcszFile:PCWSTR(wide.as_ptr()),oaifInFlags:OAIF_EXEC,..Default::default()})
    })
}

#[cfg(windows)]
fn open_path_result(p:&std::path::Path,result:windows::core::Result<()>,choose:impl FnOnce()->windows::core::Result<()>)->Result<(),String>{
    use windows::Win32::Foundation::{ERROR_CANCELLED,ERROR_NO_ASSOCIATION};
    let result=match result{
        Err(error) if error.code()==windows::core::HRESULT::from_win32(ERROR_NO_ASSOCIATION.0)&&p.is_file()=>choose(),
        other=>other,
    };
    match result{
        Err(error) if error.code()==windows::core::HRESULT::from_win32(ERROR_CANCELLED.0)=>Ok(()),
        other=>other.map_err(|_|"无法打开，请检查文件位置和默认应用".into()),
    }
}

#[cfg(not(windows))]
fn open_path(_p: &std::path::Path)->Result<(),String> {Ok(())}

#[cfg(all(test,windows))]
mod open_path_tests {
    use super::*;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED,ERROR_CANCELLED,ERROR_FILE_NOT_FOUND,ERROR_NO_ASSOCIATION};
    fn error(code:windows::Win32::Foundation::WIN32_ERROR)->windows::core::Error{windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(code.0))}

    #[test]
    fn unassociated_files_offer_open_with_and_cancellation_is_normal(){
        let path=std::env::temp_dir().join(format!("岛仔 无关联-{}.daozai-open-test",std::process::id()));
        std::fs::write(&path,b"fixture").unwrap();
        for cancel in [false,true]{
            let mut chosen=false;
            let result=open_path_result(&path,Err(error(ERROR_NO_ASSOCIATION)),||{chosen=true;if cancel{Err(error(ERROR_CANCELLED))}else{Ok(())}});
            std::fs::remove_file(&path).unwrap();
            assert!(chosen,"文件没有默认关联时应提供系统打开方式");
            assert_eq!(result,Ok(()),"用户取消选择不应显示打开失败");
            if !cancel{std::fs::write(&path,b"fixture").unwrap();}
        }
    }

    #[test]
    fn default_apps_urls_and_other_errors_never_open_the_file_picker(){
        let file=std::env::temp_dir().join(format!("daozai-open-errors-{}",std::process::id()));
        std::fs::write(&file,b"fixture").unwrap();
        for result in [Ok(()),Err(error(ERROR_ACCESS_DENIED)),Err(error(ERROR_FILE_NOT_FOUND))]{
            let success=result.is_ok();
            let actual=open_path_result(&file,result,||panic!("已有默认程序或其他打开错误不应弹出选择器"));
            assert_eq!(actual.is_ok(),success);
        }
        assert!(open_path_result(&file,Err(error(ERROR_NO_ASSOCIATION)),||Err(error(ERROR_ACCESS_DENIED))).is_err(),"选择器失败应保留错误提示");
        std::fs::remove_file(file).unwrap();
        for (path,result,success) in [
            ("https://example.com",Ok(()),true),
            ("https://example.com",Err(error(ERROR_NO_ASSOCIATION)),false),
            ("missing.daozai-open-test",Err(error(ERROR_NO_ASSOCIATION)),false),
            ("missing.daozai-open-test",Err(error(ERROR_FILE_NOT_FOUND)),false),
            ("blocked.daozai-open-test",Err(error(ERROR_ACCESS_DENIED)),false),
        ]{
            let actual=open_path_result(std::path::Path::new(path),result,||panic!("非文件关联问题不能弹出打开方式"));
            assert_eq!(actual.is_ok(),success);
        }
    }
}

fn main() -> std::process::ExitCode {
    diagnostics::install();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            diagnostics::report("岛仔启动或运行失败。", &error.to_string());
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> eframe::Result<()> {
    // 单实例（与原版同名互斥体）
    #[cfg(windows)]
    if !daozai::tray::single_instance() {
        if !daozai::tray::activate_existing(std::env::args().any(|arg|arg=="--calendar")) {
            diagnostics::report("岛仔已在运行，但暂时无法打开窗口。\n请稍后重试；若仍无法打开，请在任务管理器的“详细信息”中结束 daozai.exe 后重试。", "已有实例可能正在启动或已无响应。请稍后重试；若仍无法打开，请在任务管理器的“详细信息”中结束 daozai.exe，再重新启动。");
        }
        return Ok(());
    }
    #[cfg(windows)]
    std::thread::spawn(daozai::record_install_size);
    diagnostics::startup("初始化图形窗口");
    let viewport = egui::ViewportBuilder::default()
        .with_title("岛仔").with_icon(daozai::theme::app_icon())
        .with_inner_size([app::CANVAS_W, app::WIN_H])
        .with_decorations(false)
        .with_transparent(true)
        .with_active(false)
        .with_resizable(false)
        .with_taskbar(false)
        .with_always_on_top()
        .with_visible(false);
    let opts = eframe::NativeOptions { viewport, vsync: !cfg!(windows), ..Default::default() };
    graphics::run(opts,|opts|eframe::run_native("岛仔", opts, Box::new(|cc| Ok(Box::new(Shell::new(cc))))))
}
