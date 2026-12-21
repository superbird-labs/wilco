//! The arithmetic and rules of Your screen on Windows, apart from Windows itself so every OS
//! tests them (see `screen_win`).

/// Said when the window in front runs as administrator (or above) and Wilco does not: Windows
/// drops Wilco's input to it (UIPI).
pub const ELEVATED: &str =
    "That window runs as administrator, so Windows does not let Wilco click or type in it. Do this step yourself.";

/// Said when the window is one of Windows' own security prompts.
pub const SECURE: &str = "That is Windows' own security prompt: Wilco never acts on it.";

/// Whether Wilco may act on a top-level window of class `class` and title `title`, owned by
/// process `pid`: never Windows' security prompts, never a window above Wilco's integrity
/// level. `integrity(None)` is Wilco's own level, `integrity(Some(pid))` another process's.
pub fn may_act(
    class: &str,
    title: &str,
    pid: u32,
    integrity: impl Fn(Option<u32>) -> Option<u32>,
) -> Result<(), &'static str> {
    if never_reachable(class, title) {
        return Err(SECURE);
    }
    // medium, a normal user's, when Wilco's own cannot be read
    let ours = integrity(None).unwrap_or(0x2000);
    // a process Wilco cannot even read runs above it
    let theirs = integrity(Some(pid)).unwrap_or(u32::MAX);
    drivable(ours, theirs)
}

/// `at`, a point of the virtual screen (all screens, `(x, y, width, height)`, `at` counted from
/// its top left), in SendInput's absolute units: 0 to 65535 across the virtual desktop.
pub fn to_absolute(at: (u32, u32), virtual_screen: (i32, i32, i32, i32)) -> (i32, i32) {
    let (_, _, w, h) = virtual_screen;
    let unit = |v: u32, of: i32| ((v as i64 * 65536) / of.max(1) as i64).min(65535) as i32;
    (unit(at.0, w), unit(at.1, h))
}

/// The UTF-16 units KEYEVENTF_UNICODE sends for `text`: a surrogate pair stays in order.
pub fn utf16_inputs(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Windows' own sign-in and consent prompts, by window class and title: never listed, never
/// acted on.
pub fn never_reachable(class: &str, title: &str) -> bool {
    class == "Credential Dialog Xaml Host"
        || (class == "Windows.UI.Core.CoreWindow" && title == "Windows Security")
        || class == "$$$Secure UAP Dummy Window Class For Interim Dialog"
}

/// Whether Wilco (at integrity level `ours`) can drive a window whose process runs at
/// `theirs`: Windows drops input sent to a higher level.
pub fn drivable(ours: u32, theirs: u32) -> Result<(), &'static str> {
    match theirs > ours {
        true => Err(ELEVATED),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::is_secret_role;

    #[test]
    fn the_middle_of_one_1920_screen_is_the_middle_of_input_space() {
        assert_eq!(to_absolute((960, 540), (0, 0, 1920, 1080)), (32768, 32768));
    }

    #[test]
    fn a_second_screen_on_the_left_shifts_the_origin() {
        assert_eq!(to_absolute((0, 0), (-1920, 0, 3840, 1080)), (0, 0));
        // the last pixel lands in the last pixel, not past the edge
        assert_eq!(
            to_absolute((3839, 1079), (-1920, 0, 3840, 1080)),
            (65518, 65475)
        );
    }

    #[test]
    fn typing_an_emoji_sends_its_surrogate_pair() {
        assert_eq!(utf16_inputs("a😀"), vec![0x61, 0xD83D, 0xDE00]);
    }

    #[test]
    fn the_credential_prompt_is_never_listed() {
        assert!(never_reachable(
            "Credential Dialog Xaml Host",
            "Windows Security"
        ));
        assert!(never_reachable(
            "Windows.UI.Core.CoreWindow",
            "Windows Security"
        ));
        assert!(!never_reachable("Windows.UI.Core.CoreWindow", "Calculator"));
        assert!(!never_reachable("Notepad", "notes.txt - Notepad"));
    }

    #[test]
    fn an_elevated_or_unreadable_window_is_refused_and_a_security_prompt_never_touched() {
        const MEDIUM: u32 = 0x2000;
        const HIGH: u32 = 0x3000;
        let level = |admin: Option<u32>| {
            move |p: Option<u32>| match p {
                None => Some(MEDIUM),
                Some(7) => admin,
                Some(_) => Some(MEDIUM),
            }
        };
        assert_eq!(may_act("Notepad", "a.txt", 7, level(Some(MEDIUM))), Ok(()));
        assert_eq!(
            may_act("Notepad", "a.txt", 7, level(Some(HIGH))),
            Err(ELEVATED)
        );
        assert_eq!(
            may_act("TaskManagerWindow", "Task Manager", 7, level(None)),
            Err(ELEVATED)
        );
        assert_eq!(
            may_act(
                "Credential Dialog Xaml Host",
                "Windows Security",
                9,
                level(None)
            ),
            Err(SECURE)
        );
        // Wilco itself elevated drives an elevated window
        let both_high = |_: Option<u32>| Some(HIGH);
        assert_eq!(may_act("Notepad", "a.txt", 7, both_high), Ok(()));
    }

    #[test]
    fn uia_password_is_secret() {
        assert!(is_secret_role("password"));
    }

    #[test]
    fn a_window_above_wilcos_level_is_refused_plainly() {
        // integrity levels: medium 0x2000, high (administrator) 0x3000, system 0x4000
        assert_eq!(drivable(0x2000, 0x2000), Ok(()));
        assert_eq!(drivable(0x2000, 0x1000), Ok(()));
        assert_eq!(drivable(0x2000, 0x3000), Err(ELEVATED));
        assert_eq!(drivable(0x2000, 0x4000), Err(ELEVATED));
    }
}
