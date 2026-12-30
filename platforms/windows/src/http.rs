//! Plain HTTP requests with WinHTTP, for the extensions that ask a web service or an app on this PC
//! (AI and Spotlight) and for sync. Each request is one call that blocks until the whole answer is in, so it
//! only runs off the UI thread. An answer that's written as it goes, as a model's is, can be
//! taken piece by piece instead: see [`request_streamed`].

use windows::Win32::Networking::WinHttp::*;
use windows::core::PCWSTR;

/// Closes a WinHTTP handle when it goes.
struct Net(*mut core::ffi::c_void);

impl Drop for Net {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// What came back: the status code and the body.
pub struct Answer {
    pub status: u32,
    pub body: Vec<u8>,
}

/// What [`exchange`] does beyond asking and reading the whole answer.
#[derive(Default)]
struct Extra<'a> {
    /// Takes the answer a piece at a time.
    each: Option<&'a mut dyn FnMut(&[u8]) -> bool>,
    /// Follows no redirect, and reads this header of the answer.
    header: Option<&'a str>,
}


/// Why a request didn't get an answer at all.
#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The address isn't one Orbit can ask.
    BadAddress,
    /// Nothing answered: offline, refused or timed out.
    Unreachable,
    /// More came back than `limit`.
    TooBig,
}

/// The parts of `http://host:port/path` or `https://…`.
pub(crate) fn split_url(url: &str) -> Option<(bool, String, u16, String)> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else {
        (false, url.strip_prefix("http://")?)
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], rest[at..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || authority.starts_with('[') => (host.to_string(), port.parse().ok()?),
        _ => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    (!host.is_empty()).then_some((secure, host, port, path))
}

/// Sends `method` to `url` with `headers` ("Name: value" each) and `body`, and reads at most
/// `limit` bytes back. `wait_ms` is how long to wait for the answer to start, which for a model
/// thinking is long.
pub fn request(method: &str, url: &str, headers: &[String], body: Option<&[u8]>, wait_ms: u32, limit: usize) -> Result<Answer, Failure> {
    exchange(method, url, headers, body, wait_ms, limit, Extra::default()).map(|(answer, _)| answer)
}

/// As [`request`], with the answer's `header` too, when it has one. A redirect isn't followed, so
/// that what `headers` hold, such as a token, goes to the address asked and nowhere else.
pub fn request_with_header(method: &str, url: &str, headers: &[String], body: Option<&[u8]>, wait_ms: u32, limit: usize, header: &str) -> Result<(Answer, Option<String>), Failure> {
    exchange(method, url, headers, body, wait_ms, limit, Extra { header: Some(header), ..Default::default() })
}

/// As [`request`], but an answer with status 200 is handed to `each` a piece at a time, as it
/// arrives, and isn't kept: its `body` comes back empty. `each` says whether to go on reading.
/// Any other answer comes back whole, since it's the words for what went wrong.
pub fn request_streamed(method: &str, url: &str, headers: &[String], body: Option<&[u8]>, wait_ms: u32, limit: usize, each: &mut dyn FnMut(&[u8]) -> bool) -> Result<Answer, Failure> {
    exchange(method, url, headers, body, wait_ms, limit, Extra { each: Some(each), ..Default::default() }).map(|(answer, _)| answer)
}

fn exchange(method: &str, url: &str, headers: &[String], body: Option<&[u8]>, wait_ms: u32, limit: usize, extra: Extra) -> Result<(Answer, Option<String>), Failure> {
    let Extra { mut each, header } = extra;
    let (secure, host, port, path) = split_url(url).ok_or(Failure::BadAddress)?;
    unsafe {
        let agent = crate::util::wide(&format!("Orbit/{}", env!("CARGO_PKG_VERSION")));
        // What's told to a server on this PC in the clear is no business of a proxy's.
        let here = !secure && matches!(host.as_str(), "127.0.0.1" | "localhost");
        let proxy = if here { WINHTTP_ACCESS_TYPE_NO_PROXY } else { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY };
        let session = Net(WinHttpOpen(PCWSTR(agent.as_ptr()), proxy, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(Failure::Unreachable);
        }
        // Resolving, connecting and sending give up quickly. Waiting for the answer can be long.
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 30_000, wait_ms as i32);
        let host = crate::util::wide(&host);
        let connection = Net(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0));
        if connection.0.is_null() {
            return Err(Failure::Unreachable);
        }
        let verb = crate::util::wide(method);
        let path = crate::util::wide(&path);
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Net(WinHttpOpenRequest(connection.0, PCWSTR(verb.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if request.0.is_null() {
            return Err(Failure::Unreachable);
        }
        let option = |option: u32, value: u32| WinHttpSetOption(Some(request.0), option, Some(&value.to_le_bytes())).is_ok();
        option(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES);
        option(WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH);
        if header.is_some() && !option(WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER) {
            return Err(Failure::Unreachable);
        }
        let headers: Vec<u16> = headers.iter().map(|header| format!("{header}\r\n")).collect::<String>().encode_utf16().collect();
        let body = body.unwrap_or(&[]);
        let length = body.len() as u32;
        let data = (!body.is_empty()).then_some(body.as_ptr() as *const core::ffi::c_void);
        WinHttpSendRequest(request.0, (!headers.is_empty()).then_some(&headers[..]), data, length, length, 0).map_err(|_| Failure::Unreachable)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|_| Failure::Unreachable)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(|_| Failure::Unreachable)?;
        let header = header.and_then(|name| custom_header(&request, name));
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        let mut taken = 0usize;
        loop {
            let mut read = 0u32;
            // Read to fill the buffer, a stream would hold its first words back until there were
            // 64 KB of them. Asked for only what has arrived, each piece comes as it's sent.
            let mut want = chunk.len() as u32;
            if each.is_some() && status == 200 {
                let mut waiting = 0u32;
                WinHttpQueryDataAvailable(request.0, &mut waiting).map_err(|_| Failure::Unreachable)?;
                if waiting == 0 {
                    break;
                }
                want = want.min(waiting);
            }
            WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut core::ffi::c_void, want, &mut read).map_err(|_| Failure::Unreachable)?;
            if read == 0 {
                break;
            }
            taken += read as usize;
            if taken > limit {
                return Err(Failure::TooBig);
            }
            match &mut each {
                Some(each) if status == 200 => {
                    if !each(&chunk[..read as usize]) {
                        break;
                    }
                }
                _ => body.extend_from_slice(&chunk[..read as usize]),
            }
        }
        Ok((Answer { status, body }, header))
    }
}

/// One header of the answer, by name. None Orbit asks for is longer than the space here.
fn custom_header(request: &Net, name: &str) -> Option<String> {
    let name = crate::util::wide(name);
    let mut value = [0u16; 128];
    let mut size = std::mem::size_of_val(&value) as u32;
    unsafe {
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_CUSTOM, PCWSTR(name.as_ptr()), Some(value.as_mut_ptr() as *mut core::ffi::c_void), &mut size, std::ptr::null_mut()).ok()?;
    }
    Some(String::from_utf16_lossy(&value[..(size as usize / 2).min(value.len())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_into_their_parts() {
        assert_eq!(split_url("https://api.anthropic.com/v1/messages"), Some((true, "api.anthropic.com".into(), 443, "/v1/messages".into())));
        assert_eq!(split_url("http://127.0.0.1:4128/api/tool/play"), Some((false, "127.0.0.1".into(), 4128, "/api/tool/play".into())));
        assert_eq!(split_url("http://localhost:11434"), Some((false, "localhost".into(), 11434, "/".into())));
        assert_eq!(split_url("ftp://example.com/"), None);
        assert_eq!(split_url("https://user@example.com/"), None, "no sign-in in the address");
        assert_eq!(split_url("https://:80/"), None);
    }
}
