//! What Gallery knows of each picture, and the order it shows them in. Windows' index supplies
//! the pixel size, the length and the date, so no file is opened for them.
use super::Picture;
use crate::listing::NaturalName;
use std::{path::Path, time::SystemTime};
use windows::Win32::{Foundation::SYSTEMTIME, Globalization};

#[derive(Clone, Copy)]
pub(super) struct Media {
    width: u32,
    height: u32,
    seconds: Option<u32>,
}
impl Media {
    pub fn new(image: Option<(u32, u32)>, frame: Option<(u32, u32)>, seconds: Option<u32>) -> Self {
        let (width, height) = frame.or(image).unwrap_or_default();
        Self {
            width,
            height,
            seconds,
        }
    }
    pub fn aspect(self) -> Option<f32> {
        (self.width != 0 && self.height != 0).then(|| self.width as f32 / self.height as f32)
    }
    /// How long a video is, as its badge says it.
    pub fn length(self) -> Option<String> {
        let all = self.seconds?;
        let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
        Some(if hours == 0 {
            format!("{minutes:02}:{seconds:02}")
        } else {
            format!("{hours:02}:{minutes:02}:{seconds:02}")
        })
    }
}

impl Picture {
    pub(super) fn caption(&self, extensions: bool) -> &str {
        if extensions {
            return self.label();
        }
        self.place
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_else(|| self.label())
    }
    pub(super) fn date_time(&self) -> Option<SystemTime> {
        self.dated.or(self.modified)
    }
    fn local(&self) -> Option<SYSTEMTIME> {
        crate::details::local_time(self.date_time()?)
    }
    /// "November 2026", in the user's own way of writing it.
    pub(super) fn month(&self) -> Option<String> {
        let date = self.local()?;
        let mut text = [0u16; 128];
        let length = unsafe {
            Globalization::GetDateFormatEx(
                crate::locale::region().map_or(windows::core::PCWSTR::null(), |name| {
                    windows::core::PCWSTR(name.as_ptr())
                }),
                Globalization::DATE_YEARMONTH,
                Some(&date),
                None,
                Some(&mut text),
                None,
            )
        };
        let text = String::from_utf16_lossy(text.get(..usize::try_from(length).ok()?.max(1) - 1)?);
        // Windows puts marks for right-to-left text round it.
        Some(text.replace(['\u{200E}', '\u{200F}'], "")).filter(|text| !text.is_empty())
    }
}

/// The newest first, and those of the same second by name.
#[derive(Default)]
pub(super) struct Order {
    pub ids: Vec<usize>,
    pub years: Vec<(u16, usize)>,
}
impl Order {
    pub fn make(records: &[Picture], root: Option<&Path>) -> Self {
        let second = |i: usize| {
            let date = records[i].date_time()?;
            // The index and the disk do not keep the same fraction of a second.
            date.duration_since(SystemTime::UNIX_EPOCH)
                .map(|time| time.as_secs())
                .ok()
        };
        let mut dated: Vec<_> = (0..records.len())
            .filter(|&i| root.is_none_or(|root| records[i].place.starts_with(root)))
            .map(|i| (second(i), i))
            .collect();
        dated.sort_by_key(|&(second, _)| std::cmp::Reverse(second));
        for same in dated.chunk_by_mut(|a, b| a.0 == b.0) {
            if same.len() > 1 {
                same.sort_by_cached_key(|&(_, i)| NaturalName::new(records[i].label()));
            }
        }
        let ids: Vec<_> = dated.into_iter().map(|(_, i)| i).collect();
        let year = |i: usize| records[i].local().map(|date| date.wYear);
        let mut years = Vec::new();
        let mut first = 0;
        while first < ids.len() {
            let Some(y) = year(ids[first]) else {
                break;
            };
            years.push((y, first));
            first += 1 + ids[first + 1..].partition_point(|&i| year(i) == Some(y));
        }
        Self { ids, years }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn file(name: &str, stamp: u64) -> Picture {
        Picture {
            media: Media::new(None, None, None),
            place: Path::new(r"D:\Album").join(name),
            kind: "PNG File".into(),
            size: Some(2034),
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(stamp)),
            dated: None,
        }
    }
    #[test]
    fn the_newest_come_first_and_names_settle_a_tie() {
        let mut records = [
            file("Clip 10.mp4", 1_716_122_000),
            file("Clip 9.mp4", 1_716_122_000),
            file("Old.png", 500_000_000),
            file("Moved.png", 1_716_122_009),
        ];
        // A fraction of a second is not a difference.
        records[1].modified = records[1].modified.map(|t| t + Duration::from_millis(700));
        // Windows' own date is what counts, whatever the file system says.
        records[3].dated = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        let all = Order::make(&records, None);
        assert_eq!(all.ids, [1, 0, 3, 2]);
        assert_eq!(all.years, [(2024, 0), (2001, 2), (1985, 3)]);
        assert!(
            Order::make(&records, Some(Path::new(r"D:\Other")))
                .ids
                .is_empty()
        );
        assert!(records[0].month().is_some_and(|text| text.contains("2024")));
        assert_eq!(records[0].caption(false), "Clip 10");
    }
    #[test]
    fn a_video_has_its_frame_and_its_length() {
        let video = Media::new(None, Some((1920, 1080)), Some(3672));
        assert_eq!(video.aspect(), Some(16. / 9.));
        assert_eq!(video.length().as_deref(), Some("01:01:12"));
        let short = Media::new(None, None, Some(62));
        assert_eq!(short.length().as_deref(), Some("01:02"));
        assert_eq!(short.aspect(), None);
        assert_eq!(Media::new(Some((4, 2)), None, None).length(), None);
    }
}
