/// Try the ordinary spelling while preserving the original if Win32 would
/// normalize the candidate. Accepts a NUL-terminated UTF-16 path.
pub(super) fn normalize_windows_current_dir(
    mut path: Vec<u16>,
    is_absolute_exact: impl FnOnce(&[u16]) -> bool,
) -> Vec<u16> {
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const UNC: [u16; 4] = [b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16];
    const UNC_C: usize = VERBATIM.len() + 2;
    let Some(rest) = path.strip_prefix(&VERBATIM) else {
        return path;
    };
    let start = if rest.starts_with(&UNC) {
        // Replace the C of UNC so the candidate starts with two backslashes.
        path[UNC_C] = u16::from(b'\\');
        UNC_C
    } else {
        VERBATIM.len()
    };
    if is_absolute_exact(&path[start..]) {
        path.drain(..start);
    } else if start == UNC_C {
        path[start] = u16::from(b'C');
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_current_dir_removes_only_equivalent_verbatim_prefixes() {
        let wide = |path: &str| path.encode_utf16().chain([0]).collect::<Vec<_>>();
        for (path, candidate, exact) in [
            (r"\\?\C:\work", r"C:\work", true),
            (r"\\?\UNC\server\share", r"\\server\share", true),
            (r"\\?\C:\work\..\other", r"C:\work\..\other", false),
            (
                r"\\?\UNC\server\share\work.",
                r"\\server\share\work.",
                false,
            ),
            (r"\\?\Volume{123}\work", r"Volume{123}\work", false),
        ] {
            let actual = normalize_windows_current_dir(wide(path), |ordinary| {
                assert_eq!(ordinary, wide(candidate), "wrong ordinary cwd candidate");
                exact
            });
            assert_eq!(
                actual,
                wide(if exact { candidate } else { path }),
                "cwd spelling changed incorrectly for {path}"
            );
        }
        let path = wide(r"C:\work");
        assert_eq!(
            normalize_windows_current_dir(path.clone(), |_| panic!(
                "ordinary cwd needs no normalization"
            )),
            path
        );
    }
}
