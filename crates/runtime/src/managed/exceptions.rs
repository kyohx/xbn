use super::*;
use xb_abi::{EXCEPTION_SIGNAL, EXIT_SIGNAL, ExceptionKind};

#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) struct Exception {
    kind: ExceptionKind,
    message: String,
    location: Option<String>,
    caller_locations: Vec<String>,
    legacy: bool,
}

impl Exception {
    pub(super) fn gc_pop(&mut self) -> Option<Word> {
        self.caller_locations.pop().map(|_| 0)
    }
}

// The caller passes its initialized transfer word. A nonzero word owns one reference.
unsafe fn pending(slot: *mut Word, value: Handle) {
    let old = unsafe { slot.replace(value.into_word()) };
    unsafe { ownership::release(old) };
}

pub(super) unsafe fn construct(args: &[Word]) -> Result<Word, i32> {
    let kind = ExceptionKind::ALL
        .iter()
        .find(|&&kind| kind as Word == args[0])
        .copied()
        .ok_or(VALUE_ERROR)?;
    let message = unsafe { object_at(&args[1]) }.borrow();
    let Object::Text(message) = &*message else {
        return Err(VALUE_ERROR);
    };
    Ok(exception_value(kind, message.as_str().to_owned()))
}

pub(super) fn exception_value(kind: ExceptionKind, message: String) -> Word {
    object(Object::Exception(Exception {
        kind,
        message,
        location: None,
        caller_locations: Vec::new(),
        legacy: false,
    }))
}

fn exit_immediately(code: u8) -> ! {
    unsafe extern "C" {
        fn _Exit(status: std::ffi::c_int) -> !;
    }

    #[cfg(windows)]
    {
        // The desktop CRT may call ExitProcess, which can run DLL/FLS callbacks.
        // Terminating our own process bypasses them and does not return on success.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
        }
        // SAFETY: the current-process pseudo-handle is always valid.
        unsafe { TerminateProcess(GetCurrentProcess(), u32::from(code)) };
    }
    // C99 immediate termination; also preserve the status if the Windows call fails.
    // SAFETY: _Exit accepts any C int and does not return.
    unsafe { _Exit(i32::from(code)) }
}

pub(super) unsafe fn request_exit(code: Word, now: bool, slot: *mut Word) -> Result<Word, i32> {
    let code = u8::try_from(code).map_err(|_| VALUE_ERROR)?;
    if now {
        exit_immediately(code);
    }
    unsafe { pending(slot, Handle::new(Object::Exit(code))) };
    Err(EXIT_SIGNAL)
}

const _: () = assert!(xb_abi::THREAD_MAX_THREADS == 64);

fn runtime_error(status: i32) -> (ExceptionKind, &'static str) {
    match status {
        xb_abi::ADD_OVERFLOW => (
            ExceptionKind::OverflowError,
            "int の加算がオーバーフローしました",
        ),
        2 => (
            ExceptionKind::OverflowError,
            "int の単項マイナスがオーバーフローしました",
        ),
        3 => (
            ExceptionKind::ValueError,
            "ValueError: for の増分に 0 は指定できません",
        ),
        4 => (
            ExceptionKind::ValueError,
            "ValueError: モジュール変数が初期化されていません",
        ),
        INDEX_ERROR => (ExceptionKind::IndexError, "IndexError: 添字が範囲外です"),
        VALUE_ERROR => (ExceptionKind::ValueError, "ValueError: 値が範囲外です"),
        SIZE_OVERFLOW => (
            ExceptionKind::OverflowError,
            "OverflowError: 格納サイズが範囲外です",
        ),
        xb_abi::KEY_ERROR => (
            ExceptionKind::KeyError,
            "KeyError: 辞書にキーが存在しません",
        ),
        xb_abi::FILE_ERROR => (
            ExceptionKind::FileError,
            "FileError: ファイル操作に失敗しました",
        ),
        xb_abi::PROCESS_ERROR => (
            ExceptionKind::ProcessError,
            "ProcessError: プロセスの実行に失敗しました",
        ),
        xb_abi::NETWORK_ERROR => (
            ExceptionKind::NetworkError,
            "NetworkError: 通信操作に失敗しました",
        ),
        xb_abi::EOF_ERROR => (ExceptionKind::EOFError, "EOFError: 入力が終了しました"),
        xb_abi::ZERO_DIVISION => (
            ExceptionKind::ZeroDivisionError,
            "ZeroDivisionError: int を 0 で除算しました",
        ),
        xb_abi::INTEGER_OVERFLOW => (
            ExceptionKind::OverflowError,
            "OverflowError: int の演算が範囲外です",
        ),
        xb_abi::STREAM_ACTIVE => (
            ExceptionKind::ValueError,
            "ValueError: 反復中のストリームを再び反復できません",
        ),
        xb_abi::TIMEOUT_ERROR => (
            ExceptionKind::TimeoutError,
            "TimeoutError: 待機時間を超えました",
        ),
        xb_abi::RESOURCE_LIMIT_ERROR => (
            ExceptionKind::ResourceLimitError,
            "ResourceLimitError: ワーカースレッド数の上限 (64) に達しました",
        ),
        xb_abi::STDIN_BUSY_ERROR => (
            ExceptionKind::ResourceLimitError,
            "ResourceLimitError: 別のスレッドが標準入力を読み取り中です",
        ),
        xb_abi::TCP_DIRECTION_BUSY_ERROR => (
            ExceptionKind::ResourceLimitError,
            "ResourceLimitError: TCP 接続で同じ方向の通信処理を実行中です",
        ),
        xb_abi::UDP_DIRECTION_BUSY_ERROR => (
            ExceptionKind::ResourceLimitError,
            "ResourceLimitError: UDP ソケットで同じ方向の通信処理を実行中です",
        ),
        _ => (ExceptionKind::Error, "不明な実行時エラーです"),
    }
}

unsafe fn location(ptr: *const u8, len: usize) -> Option<String> {
    if len == 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// The generated program guarantees that the nonempty location names static ELF data.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_record_failure(
    status: i32,
    ptr: *const u8,
    len: usize,
    caller: i32,
    slot: *mut Word,
) {
    if status == EXIT_SIGNAL {
        return;
    }
    let location = unsafe { location(ptr, len) };
    if status == EXCEPTION_SIGNAL {
        if caller != 0
            && let Some(location) = location
        {
            let value = unsafe { slot.read() };
            if value != 0
                && let Object::Exception(exception) =
                    &mut *unsafe { object_at(&value) }.borrow_mut()
            {
                exception.caller_locations.push(location);
            }
        }
    } else {
        let (kind, message) = runtime_error(status);
        unsafe {
            pending(
                slot,
                Handle::new(Object::Exception(Exception {
                    kind,
                    message: message.into(),
                    location,
                    caller_locations: Vec::new(),
                    legacy: true,
                })),
            )
        };
    }
}

/// Borrows a live managed value. The pending slot retains its own share.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_raise(value: Word, ptr: *const u8, len: usize, slot: *mut Word) {
    let handle = unsafe { Handle::acquire(value) }.expect("exception is nonnull");
    if let Object::Exception(exception) = &mut *handle.borrow_mut()
        && exception.location.is_none()
    {
        exception.location = unsafe { location(ptr, len) };
    }
    unsafe { pending(slot, handle) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_pending_kind(slot: *const Word) -> Word {
    let word = unsafe { slot.read() };
    if word == 0 {
        return 0;
    }
    match &*unsafe { object_at(&word) }.borrow() {
        Object::Exception(exception) => exception.kind as Word,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_take_pending(slot: *mut Word) -> Word {
    unsafe { slot.replace(0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_report_runtime_error(status: i32, slot: *mut Word) -> i32 {
    let word = unsafe { xb_take_pending(slot) };
    let error = unsafe { Handle::from_owned_word(word) };
    if status == 0 {
        return 0;
    }
    let mut stderr = io::stderr().lock();
    if let Some(error) = error {
        match &*error.borrow() {
            Object::Exit(code) => return i32::from(*code),
            Object::Exception(exception) => {
                if exception.legacy {
                    let _ = writeln!(stderr, "実行時エラー: {}", exception.message);
                    if !exception.message.starts_with(exception.kind.name()) {
                        let _ = writeln!(stderr, "  例外型: {}", exception.kind.name());
                    }
                } else {
                    let _ = writeln!(
                        stderr,
                        "実行時エラー: {}: {}",
                        exception.kind.name(),
                        exception.message
                    );
                }
                if let Some(location) = &exception.location {
                    let _ = writeln!(stderr, "  発生位置: {location}");
                }
                for frame in &exception.caller_locations {
                    let _ = writeln!(stderr, "  呼び出し位置: {frame}");
                }
                return 1;
            }
            _ => {}
        }
    }
    let (_, message) = runtime_error(status);
    let _ = writeln!(stderr, "実行時エラー: {message}");
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_restore_pending(value: Word, slot: *mut Word) {
    let handle = unsafe { Handle::acquire(value) }.expect("saved transfer is nonnull");
    unsafe { pending(slot, handle) };
}

#[cfg(test)]
mod resource_limit_tests {
    use super::*;

    #[test]
    fn resource_limits_preserve_kind_and_identify_the_resource() {
        let (kind, workers) = runtime_error(xb_abi::RESOURCE_LIMIT_ERROR);
        assert_eq!(kind, ExceptionKind::ResourceLimitError);
        assert_eq!(
            workers,
            "ResourceLimitError: ワーカースレッド数の上限 (64) に達しました"
        );
        let (kind, stdin) = runtime_error(xb_abi::STDIN_BUSY_ERROR);
        assert_eq!(kind, ExceptionKind::ResourceLimitError);
        assert!(stdin.contains("標準入力"));
        let (kind, tcp) = runtime_error(xb_abi::TCP_DIRECTION_BUSY_ERROR);
        assert_eq!(kind, ExceptionKind::ResourceLimitError);
        assert!(tcp.contains("TCP"));
        let (kind, udp) = runtime_error(xb_abi::UDP_DIRECTION_BUSY_ERROR);
        assert_eq!(kind, ExceptionKind::ResourceLimitError);
        assert!(udp.contains("UDP"));
    }
}
