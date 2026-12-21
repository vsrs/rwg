//! Receiving through a separate process's real OLE modal loop.
use super::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

impl Session {
    pub(super) fn drop_steps(&mut self) {
        self.drop_steps_impl(true);
    }
    pub(super) fn drop_disabled_steps(&mut self) {
        self.drop_steps_impl(false);
    }
    fn drop_steps_impl(&mut self, enabled: bool) {
        let root = self.shots.parent().unwrap().parent().unwrap();
        let fixtures = self.shots.join("drop-fixtures");
        std::fs::create_dir_all(fixtures.join("folder")).unwrap();
        std::fs::write(fixtures.join("one.txt"), "native drop fixture").unwrap();
        let mut source = Command::new("powershell.exe")
            .args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(root.join("xtask/win/file-source.ps1"))
            .arg("-FixtureDir")
            .arg(&fixtures)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let source_lines = output_lines(&mut source);
        let result = self.drop_run(source.id(), enabled, &source_lines);
        mouse(MOUSEEVENTF_LEFTUP);
        // Only this helper process was started by this test.
        let _ = source.kill();
        let _ = source.wait();
        if let Err(error) = result {
            self.check(&format!("native drop: {error}"), false);
        }
        post_close(self.hwnd);
        let code = poll(5, || self.child.try_wait().ok().flatten());
        self.check(
            "drop receiver closes normally",
            code.is_some_and(|c| c.success()),
        );
    }
    fn drop_run(
        &mut self,
        source_pid: u32,
        enabled: bool,
        source_lines: &Receiver<String>,
    ) -> Result<(), String> {
        self.hwnd = poll(10, || main_window(self.child.id())).ok_or("receiver missing")?;
        let source = poll(15, || {
            titled_window(source_pid, "OLE file source (rwg verification)")
        })
        .ok_or("OLE source missing")?;
        self.foreground(self.hwnd);
        self.shot("drop-before");
        self.drag_files(source, (80.0, 150.0));
        if !enabled {
            mouse(MOUSEEVENTF_LEFTUP);
            if !source_result(source_lines, "None") {
                return Err("feature-off receiver did not reject Copy".into());
            }
            if self
                .lines
                .try_iter()
                .any(|line| line.contains("DROP preview") || line.contains("DROP accepted"))
            {
                return Err("feature-off receiver delivered native data".into());
            }
            self.shot("drop-feature-off");
            self.check(
                "feature-off window rejects real OLE drops without native events",
                true,
            );
            return Ok(());
        }
        if !self.drop_line("DROP preview ", 5) {
            return Err("no native enter/preview".into());
        }
        self.shot("drop-hover");
        mouse(MOUSEEVENTF_LEFTUP);
        if !self.drop_line("DROP accepted ", 5) {
            return Err("native Copy drop not delivered".into());
        }
        if !source_result(source_lines, "Copy") {
            return Err("source did not receive Copy completion".into());
        }
        self.shot("drop-accepted");
        self.check("OLE files enter, preview and Copy drop reach JS", true);

        self.drag_files(source, (80.0, 150.0));
        if !self.drop_line("DROP preview ", 5) {
            return Err("second session did not prepare".into());
        }
        // OLE owns the foreground source while dragging; Esc goes there.
        key(source_pid, VK_ESCAPE);
        mouse(MOUSEEVENTF_LEFTUP);
        if !self.drop_line("DROP leave", 5) {
            return Err("Esc did not clean up hover".into());
        }
        self.check("OLE cancellation clears the receiver", true);

        self.drag_files(source, (80.0, 150.0));
        if !self.drop_line("DROP preview ", 5) {
            return Err("third session did not prepare".into());
        }
        let outside = self.to_screen((10.0, 10.0));
        // SAFETY: real pointer input on our test-owned receiving window.
        unsafe {
            let _ = SetCursorPos(outside.x, outside.y);
        }
        if !self.drop_line("DROP leave", 5) {
            return Err("target leave was not routed".into());
        }
        mouse(MOUSEEVENTF_LEFTUP);
        std::thread::sleep(Duration::from_millis(250));
        if self
            .lines
            .try_iter()
            .any(|line| line.contains("DROP accepted"))
        {
            return Err("nonaccepting target accepted drop".into());
        }
        self.check("releasing outside the drop target rejects Copy", true);

        self.foreground(self.hwnd);
        for cancel in [false, true] {
            let start = self.to_screen((100.0, 300.0));
            let end = self.to_screen((180.0, 160.0));
            // SAFETY: both points are inside this test's receiving window.
            unsafe {
                let _ = SetCursorPos(start.x, start.y);
            }
            mouse(MOUSEEVENTF_LEFTDOWN);
            std::thread::sleep(Duration::from_millis(100));
            // SAFETY: cross the threshold over the source, then enter the zone.
            unsafe {
                let _ = SetCursorPos(start.x + 14, start.y - 10);
            }
            std::thread::sleep(Duration::from_millis(300));
            // SAFETY: screen coordinates computed above.
            unsafe {
                let _ = SetCursorPos(end.x, end.y);
            }
            if !self.drop_line("DROP preview {", 5) {
                return Err("local drag did not enter the same window".into());
            }
            self.shot("drop-local-hover");
            if cancel {
                key(self.child.id(), VK_ESCAPE);
            }
            mouse(MOUSEEVENTF_LEFTUP);
            if !cancel && !self.drop_line("LOCAL accepted A note copied inside rwg", 5) {
                return Err("no local data on drop".into());
            }
            let expected = if cancel {
                "LOCAL result none"
            } else {
                "LOCAL result copy"
            };
            if !self.drop_line(expected, 5) {
                return Err(format!("missing {expected}"));
            }
            self.check(expected, true);
        }

        self.drag_files(source, (80.0, 150.0));
        if !self.drop_line("DROP preview ", 5) {
            return Err("last session did not prepare".into());
        }
        post_close(self.hwnd);
        mouse(MOUSEEVENTF_LEFTUP);
        let closed = poll(5, || self.child.try_wait().ok().flatten()).is_some_and(|c| c.success());
        self.check("closing during native hover does not strand OLE", closed);
        Ok(())
    }
    fn drag_files(&self, source: HWND, at: (f32, f32)) {
        // The source is a second process created by this test, verified by
        // titled_window above. Session::foreground deliberately allows only
        // the receiver process.
        // SAFETY: the source handle belongs to the process started above.
        unsafe {
            let _ = SetWindowPos(
                source,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
            let _ = SetForegroundWindow(source);
        }
        std::thread::sleep(Duration::from_millis(150));
        let mut start = POINT { x: 100, y: 70 };
        // SAFETY: test-owned source and output coordinate.
        unsafe {
            let _ = ClientToScreen(source, &mut start);
            let _ = SetCursorPos(start.x, start.y);
        }
        mouse(MOUSEEVENTF_LEFTDOWN);
        std::thread::sleep(Duration::from_millis(120));
        // Cross the system drag threshold before entering the receiver.
        // SAFETY: moves from the verified test source toward our receiver.
        unsafe {
            let _ = SetCursorPos(start.x + 12, start.y + 12);
        }
        std::thread::sleep(Duration::from_millis(200));
        let point = self.to_screen(at);
        // SAFETY: receiving-window client coordinates converted above.
        unsafe {
            let _ = SetCursorPos(point.x, point.y);
        }
        std::thread::sleep(Duration::from_millis(350));
    }
    fn drop_line(&self, want: &str, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.lines.recv_timeout(left) {
                Ok(line) if line.contains(want) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    }
}

fn source_result(lines: &Receiver<String>, effect: &str) -> bool {
    let want = format!("SOURCE result {effect}");
    let end = Instant::now() + Duration::from_secs(5);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match lines.recv_timeout(left) {
            Ok(line) if line.trim() == want => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}
