use std::{
    io::{self, Write},
    process::ChildStdin,
    sync::mpsc::{Receiver, SyncSender},
};

pub(crate) struct WriteResult {
    pub(crate) result: io::Result<()>,
    // A partial write can leave both the old and current frame in the pipe.
    // The encoder retains this result until ffmpeg has exited.
    _in_flight: [Option<Vec<u8>>; 2],
}

pub(crate) fn write(
    mut stdin: ChildStdin,
    mut splice: bool,
    pending: Receiver<Vec<u8>>,
    recycle: SyncSender<Vec<u8>>,
) -> WriteResult {
    let mut previous = None;
    for frame in pending {
        if let Err(error) = send(&mut stdin, &frame, &mut splice) {
            return WriteResult {
                result: Err(error),
                _in_flight: [previous, Some(frame)],
            };
        }

        // Every spliced frame is larger than the pipe capacity. Once its
        // successor is written, ffmpeg must have read every byte of this frame.
        if let Some(frame) = previous.take() {
            let _ = recycle.send(frame);
        }
        if splice {
            previous = Some(frame);
        } else {
            let _ = recycle.send(frame);
        }
    }
    WriteResult {
        result: Ok(()),
        _in_flight: [previous, None],
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn configure(stdin: &ChildStdin, frame_bytes: usize) -> bool {
    use rustix::pipe::{fcntl_getpipe_size, fcntl_setpipe_size};

    // Linux may decline a larger pipe depending on the user's pipe quota.
    let _ = fcntl_setpipe_size(stdin, frame_bytes.min(1024 * 1024));
    fcntl_getpipe_size(stdin).is_ok_and(|capacity| frame_bytes > capacity)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn configure(_: &ChildStdin, _: usize) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn send(stdin: &mut ChildStdin, frame: &[u8], splice: &mut bool) -> io::Result<()> {
    if *splice {
        use rustix::{
            io::Errno,
            pipe::{IoSliceRaw, SpliceFlags, vmsplice},
        };

        let mut remaining = frame;
        while !remaining.is_empty() {
            let iov = [IoSliceRaw::from_slice(remaining)];
            // SAFETY: stdin is the write end of the pipe. Without GIFT, the
            // kernel borrows these pages until ffmpeg reads them. write()
            // retains the allocations across success, EOF and partial failure.
            match unsafe { vmsplice(&*stdin, &iov, SpliceFlags::empty()) } {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => remaining = &remaining[written..],
                Err(Errno::INTR) => continue,
                Err(Errno::NOSYS | Errno::PERM | Errno::ACCESS)
                    if remaining.len() == frame.len() =>
                {
                    *splice = false;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if *splice {
            return Ok(());
        }
    }

    stdin.write_all(frame)
}

#[cfg(not(target_os = "linux"))]
fn send(stdin: &mut ChildStdin, frame: &[u8], _: &mut bool) -> io::Result<()> {
    stdin.write_all(frame)
}
