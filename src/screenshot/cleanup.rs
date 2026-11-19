//! 按截图的本地日期筛选；确认时固定文件列表，后台只处理这份列表。
use std::{collections::HashSet, path::{Path, PathBuf}};
use chrono::NaiveDate;
use super::store::{Entry, Key, Recycled};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope { All, BeforeThreeDays, BeforeSevenDays, Today, RecentThreeDays }

impl Scope {
    pub const ALL: [Self; 5] = [Self::All, Self::BeforeThreeDays, Self::BeforeSevenDays, Self::Today, Self::RecentThreeDays];

    pub fn label(self) -> &'static str {
        match self { Self::All => "所有", Self::BeforeThreeDays => "3天以前的", Self::BeforeSevenDays => "7天以前的", Self::Today => "今天的", Self::RecentThreeDays => "3天以内的" }
    }

    pub fn matches(self, key: Key, today: NaiveDate) -> bool {
        if self == Self::All { return true; }
        let date = key.stamp / 1_000_000_000;
        let Some(date) = NaiveDate::from_ymd_opt((date / 10000) as i32, (date / 100 % 100) as u32, (date % 100) as u32) else { return false };
        let age = today.signed_duration_since(date).num_days();
        match self { Self::All => true, Self::BeforeThreeDays => age >= 3, Self::BeforeSevenDays => age >= 7, Self::Today => age == 0, Self::RecentThreeDays => (0..3).contains(&age) }
    }

    pub fn detail(self) -> &'static str {
        match self { Self::All => "当前截图目录中的所有截图", Self::BeforeThreeDays => "不含今天、昨天和前天", Self::BeforeSevenDays => "不含今天及之前六天", Self::Today => "本地日期为今天的截图", Self::RecentThreeDays => "包含今天、昨天和前天" }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request { pub root: PathBuf, pub paths: Vec<PathBuf> }

impl Request {
    pub fn select(root: &Path, entries: &[Entry], scope: Scope, today: NaiveDate) -> Self {
        let paths = entries.iter().filter(|entry| scope.matches(entry.key, today)).map(|entry| entry.path.clone()).collect();
        Self { root: root.to_path_buf(), paths }
    }
}

#[derive(Debug, Default)]
pub struct Report { pub total: usize, pub removed: Vec<PathBuf>, pub failed: usize, pub first_error: Option<String>, pub cancelled: bool }

impl Report {
    pub fn message(&self) -> String {
        let mut text = format!("已移入回收站 {} 张", self.removed.len());
        if self.failed > 0 { text.push_str(&format!("，{} 张失败", self.failed)); }
        if self.cancelled { text.push_str(&format!("，已保留其余 {} 张", self.total.saturating_sub(self.removed.len() + self.failed))); }
        if let Some(error) = &self.first_error { text.push_str(&format!("：{error}")); }
        text
    }
}

#[cfg(windows)]
pub fn run(request: &Request) -> Report {
    run_with(&request.paths, |path| super::store::recycle(&request.root, path))
}

fn run_with(paths: &[PathBuf], mut recycle: impl FnMut(&Path) -> Result<Recycled, String>) -> Report {
    let mut seen = HashSet::new();
    let paths: Vec<_> = paths.iter().filter(|path| seen.insert((*path).clone())).collect();
    let mut report = Report { total: paths.len(), ..Default::default() };
    for path in paths {
        match recycle(path) {
            Ok(Recycled::Done) => report.removed.push(path.clone()),
            Ok(Recycled::Declined) => { report.cancelled = true; break; }
            Err(error) => { report.failed += 1; report.first_error.get_or_insert(error); }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(date: NaiveDate) -> Key {
        super::super::store::parse_name(&super::super::store::file_name(date.and_hms_opt(23, 59, 59).unwrap(), 0)).unwrap()
    }

    #[test]
    fn calendar_day_ranges_cover_boundaries_and_exclude_future_dates() {
        for today in [NaiveDate::from_ymd_opt(2026, 11, 9).unwrap(), NaiveDate::from_ymd_opt(2024, 3, 1).unwrap(), NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()] {
            for age in -1..=8 {
                let key = key(today - chrono::Duration::days(age));
                let actual = Scope::ALL.map(|scope| scope.matches(key, today));
                assert_eq!(actual, [true, age >= 3, age >= 7, age == 0, (0..3).contains(&age)], "{today} / {age}");
            }
        }
        assert!(!Scope::Today.matches(Key { stamp: 20260230_120000_000, sequence: 0 }, NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()));
    }

    #[test]
    fn confirmed_request_does_not_expand_when_new_screenshots_arrive() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let mut entries = vec![Entry { path: "one.png".into(), key: key(today) }];
        let request = Request::select(Path::new("shots"), &entries, Scope::All, today);
        entries.push(Entry { path: "new.png".into(), key: key(today) });
        assert_eq!(request.paths, [PathBuf::from("one.png")]);
    }

    #[test]
    fn partial_failure_and_cancel_report_only_successes_and_stop_prompting() {
        let paths: Vec<PathBuf> = ["ok", "ok", "failed", "cancel", "untouched"].map(PathBuf::from).into();
        let mut called = Vec::new();
        let report = run_with(&paths, |path| {
            called.push(path.to_path_buf());
            match path.to_str().unwrap() { "ok" => Ok(Recycled::Done), "failed" => Err("denied".into()), "cancel" => Ok(Recycled::Declined), _ => panic!("取消后不能继续删除") }
        });
        assert_eq!(called.len(), 3);
        assert_eq!(report.total, 4);
        assert_eq!(report.removed, [PathBuf::from("ok")]);
        assert_eq!(report.failed, 1);
        assert!(report.cancelled);
        assert!(report.message().contains("保留其余 2 张"));
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "仅对自动生成的临时截图验证 Windows 回收站"]
    fn native_cleanup_recycles_only_owned_fixture_files() {
        let root = std::env::temp_dir().join(format!("daozai-cleanup-native-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let at = NaiveDate::from_ymd_opt(2026,11,9).unwrap().and_hms_opt(12,0,0).unwrap();
        let saved = super::super::store::save_png(&[1,2,3,255],1,1,&root,at).unwrap();
        let foreign = root.join("keep.txt");std::fs::write(&foreign,b"keep").unwrap();
        let report = run(&Request{root,paths:vec![saved.clone(),foreign.clone()]});
        assert_eq!(report.removed,[saved.clone()]);
        assert_eq!(report.failed,1);
        assert!(!saved.exists());assert!(foreign.exists());
    }
}
