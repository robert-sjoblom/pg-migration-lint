//! Running a child process whose output and running time are not trusted.
//!
//! The bridge reads changelogs of the pull request under review, so what it
//! prints and how long it runs are partly the changelog's to choose. [`run`]
//! is `Command::output` with three bounds ([`Limits`]): the child is killed
//! when it has not exited within the timeout, it is killed when its stdout
//! passes a cap, and of its stderr only the first and the last lines are
//! kept ([`FirstAndLast`]).
//!
//! Each pipe is read by a thread of its own, in chunks, so neither pipe
//! fills while the other is read and nothing past a cap is ever held. The
//! calling thread waits for the readers and then for the exit, never past
//! the deadline: a child that is blocked on a write, or that closed its
//! pipes and sleeps, is stopped like one that prints forever.
//!
//! Only the child itself is killed, and it is reaped. A process the child
//! started is not: it keeps running, and while it holds a pipe open that
//! pipe's reader stays blocked. [`run`] never joins a reader, so it returns
//! all the same: at the timeout, or, when the child itself has exited,
//! [`Limits::wait_for_output_after_exit`] later
//! ([`Failure::OutputHeldOpen`]). The bridge starts no process.
//!
//! The child gets no process group of its own. It stays in the caller's, so
//! a signal sent to that group, such as a terminal's interrupt, reaches it.

use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The bounds [`run`] keeps a child within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long the child may run before it is killed.
    pub timeout: Duration,
    /// How many bytes of stdout are kept. A child that prints more is killed.
    pub stdout_cap: usize,
    /// How many bytes of stderr are kept at most: the whole lines in the
    /// first half and in the last half of this, with a line between them
    /// that says how much was left out.
    pub stderr_cap: usize,
    /// How long a pipe may stay open after the child has exited. The exit
    /// closes the child's ends, so a pipe that is open after it is held by
    /// a process the child started.
    pub wait_for_output_after_exit: Duration,
}

/// What a child that exited within its [`Limits`] left.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// With the line of [`Limits::stderr_cap`] in it when the child printed
    /// more than the cap.
    pub stderr: Vec<u8>,
}

/// Why [`run`] has no [`Output`]. The child is not running any more.
#[derive(Debug)]
pub enum Failure {
    /// The program could not be started.
    NotStarted(std::io::Error),
    /// The child was killed at the timeout. `stderr` is what it had printed
    /// there, kept as [`Output::stderr`] is.
    TimedOut { stderr: Vec<u8> },
    /// The child was killed because its stdout passed the cap.
    StdoutPassedItsCap { stderr: Vec<u8> },
    /// The child exited with `status`, and a pipe of it was still open
    /// [`Limits::wait_for_output_after_exit`] later: a process the child
    /// started holds it, so the output has no end to read to. `stderr` is
    /// what the child printed there when that pipe was read to its end,
    /// and empty when it is the one held open.
    OutputHeldOpen { status: ExitStatus, stderr: Vec<u8> },
    /// A pipe of the child could not be read, or its exit not waited for.
    /// The child was killed.
    NotRead(std::io::Error),
}

/// How long a killed child's stderr reader is waited for. The kill closes
/// the pipe, so the reader ends at once unless another process holds it.
const WAIT_FOR_STDERR_OF_A_KILLED_CHILD: Duration = Duration::from_secs(1);

const READ_CHUNK_BYTES: usize = 64 * 1024;

const FIRST_WAIT_FOR_THE_EXIT: Duration = Duration::from_millis(1);
const LONGEST_WAIT_FOR_THE_EXIT: Duration = Duration::from_millis(20);

/// How often the exit of a child is looked for while its pipes are open.
const LOOK_FOR_THE_EXIT_EVERY: Duration = Duration::from_millis(50);

/// Runs `command` to its exit with stdin closed, within `limits`.
///
/// # Errors
///
/// A [`Failure`] when the child was not started, or was killed because it
/// passed a limit or could not be read.
pub fn run(command: &mut Command, limits: &Limits) -> Result<Output, Failure> {
    run_keeping_the_readers(command, limits).result
}

/// The threads that read a child's pipes. They are never joined: one may
/// stay blocked on a pipe that another process holds open.
type Readers = Vec<JoinHandle<()>>;

/// A run with what only its tests look at: the readers and the child's id.
#[cfg_attr(not(test), expect(dead_code))]
struct Ran {
    result: Result<Output, Failure>,
    readers: Readers,
    /// The process id the child had. `None`: it was not started.
    child_id: Option<u32>,
}

impl Ran {
    fn without_a_reader(failure: Failure, child_id: Option<u32>) -> Self {
        Self {
            result: Err(failure),
            readers: Vec::new(),
            child_id,
        }
    }
}

fn run_keeping_the_readers(command: &mut Command, limits: &Limits) -> Ran {
    let deadline = Deadline::after(limits.timeout);
    let mut child = match command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return Ran::without_a_reader(Failure::NotStarted(error), None),
    };
    let child_id = Some(child.id());

    let (sender, events) = channel();
    let stdout_cap = limits.stdout_cap;
    let stderr_cap = limits.stderr_cap;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let started = start_reader("stdout", sender.clone(), move || {
        Event::Stdout(stdout_pipe.map_or(Ok(Some(Vec::new())), |pipe| read_up_to(pipe, stdout_cap)))
    })
    .and_then(|stdout_reader| {
        let stderr_reader = start_reader("stderr", sender, move || {
            Event::Stderr(
                stderr_pipe.map_or(Ok(Vec::new()), |pipe| read_first_and_last(pipe, stderr_cap)),
            )
        })?;
        Ok(vec![stdout_reader, stderr_reader])
    });
    let readers = match started {
        Ok(readers) => readers,
        Err(error) => {
            kill_and_reap(&mut child);
            return Ran::without_a_reader(Failure::NotRead(error), child_id);
        }
    };

    let mut read = ReadSoFar::default();
    let waited = wait_for_output_and_exit(&mut child, &events, &deadline, limits, &mut read);
    let result = match waited {
        Ok(status) => Ok(Output {
            status,
            stdout: read.stdout.unwrap_or_default(),
            stderr: read.stderr.unwrap_or_default(),
        }),
        Err(stopped) => {
            kill_and_reap(&mut child);
            let stderr_of_the_killed_child = |read: ReadSoFar| {
                read.stderr
                    .or_else(|| stderr_of_a_killed_child(&events))
                    .unwrap_or_default()
            };
            Err(match stopped {
                Stopped::TimedOut => Failure::TimedOut {
                    stderr: stderr_of_the_killed_child(read),
                },
                Stopped::StdoutPassedItsCap => Failure::StdoutPassedItsCap {
                    stderr: stderr_of_the_killed_child(read),
                },
                Stopped::OutputHeldOpen(status) => Failure::OutputHeldOpen {
                    status,
                    stderr: read.stderr.unwrap_or_default(),
                },
                Stopped::NotRead(error) => Failure::NotRead(error),
            })
        }
    };
    Ran {
        result,
        readers,
        child_id,
    }
}

fn start_reader(
    stream: &str,
    sender: Sender<Event>,
    read: impl FnOnce() -> Event + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("child-{stream}-reader"))
        .spawn(move || {
            let _ = sender.send(read());
        })
}

/// A pipe of the child read to its end, or until its reader gave up.
enum Event {
    /// `None`: the child printed more than the cap, and the reader stopped.
    Stdout(std::io::Result<Option<Vec<u8>>>),
    Stderr(std::io::Result<Vec<u8>>),
}

#[derive(Default)]
struct ReadSoFar {
    stdout: Option<Vec<u8>>,
    stderr: Option<Vec<u8>>,
}

enum Stopped {
    TimedOut,
    StdoutPassedItsCap,
    OutputHeldOpen(ExitStatus),
    NotRead(std::io::Error),
}

fn wait_for_output_and_exit(
    child: &mut Child,
    events: &Receiver<Event>,
    deadline: &Deadline,
    limits: &Limits,
    read: &mut ReadSoFar,
) -> Result<ExitStatus, Stopped> {
    let mut wait_for_the_exit = FIRST_WAIT_FOR_THE_EXIT;
    let mut exited: Option<(ExitStatus, Deadline)> = None;
    loop {
        if exited.is_none()
            && let Some(status) = child.try_wait().map_err(Stopped::NotRead)?
        {
            exited = Some((status, Deadline::after(limits.wait_for_output_after_exit)));
        }
        let both_pipes_are_read = read.stdout.is_some() && read.stderr.is_some();
        if both_pipes_are_read && let Some((status, _)) = exited {
            return Ok(status);
        }
        let time_left = deadline.time_left().ok_or(Stopped::TimedOut)?;
        if both_pipes_are_read {
            std::thread::sleep(wait_for_the_exit.min(time_left));
            wait_for_the_exit = (wait_for_the_exit * 2).min(LONGEST_WAIT_FOR_THE_EXIT);
            continue;
        }
        let wait_for_a_reader = match &exited {
            Some((status, output_may_stay_open_until)) => output_may_stay_open_until
                .time_left()
                .ok_or(Stopped::OutputHeldOpen(*status))?,
            None => LOOK_FOR_THE_EXIT_EVERY,
        };
        match events.recv_timeout(wait_for_a_reader.min(time_left)) {
            Ok(Event::Stdout(Ok(Some(stdout)))) => read.stdout = Some(stdout),
            Ok(Event::Stdout(Ok(None))) => return Err(Stopped::StdoutPassedItsCap),
            Ok(Event::Stderr(Ok(stderr))) => read.stderr = Some(stderr),
            Ok(Event::Stdout(Err(error)) | Event::Stderr(Err(error))) => {
                return Err(Stopped::NotRead(error));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Stopped::NotRead(std::io::Error::other(
                    "a thread that read the output of the child ended without a result",
                )));
            }
        }
    }
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn stderr_of_a_killed_child(events: &Receiver<Event>) -> Option<Vec<u8>> {
    let deadline = Deadline::after(WAIT_FOR_STDERR_OF_A_KILLED_CHILD);
    while let Some(time_left) = deadline.time_left() {
        match events.recv_timeout(time_left) {
            Ok(Event::Stderr(stderr)) => return stderr.ok(),
            Ok(Event::Stdout(_)) => {}
            Err(_) => return None,
        }
    }
    None
}

/// The moment a child is killed. `None`: later than the clock can say.
struct Deadline(Option<Instant>);

impl Deadline {
    fn after(timeout: Duration) -> Self {
        Self(Instant::now().checked_add(timeout))
    }

    /// `None` once the deadline has passed.
    fn time_left(&self) -> Option<Duration> {
        match self.0 {
            None => Some(Duration::MAX),
            Some(deadline) => deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero()),
        }
    }
}

/// Everything `pipe` holds, or `None` as soon as that is more than `cap`
/// bytes.
fn read_up_to(mut pipe: impl Read, cap: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut kept = Vec::new();
    let mut chunk = vec![0; READ_CHUNK_BYTES];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return Ok(Some(kept)),
            Ok(count) if kept.len() + count > cap => return Ok(None),
            Ok(count) => kept.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// `pipe` read to its end, holding at most `cap` bytes of it at any time
/// ([`FirstAndLast`]).
fn read_first_and_last(mut pipe: impl Read, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut kept = FirstAndLast::of_at_most(cap);
    let mut chunk = vec![0; READ_CHUNK_BYTES];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return Ok(kept.with_a_line_for_what_was_left_out()),
            Ok(count) => kept.push(&chunk[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// The first and the last lines of a stream, at most `cap` bytes together,
/// and how many bytes between them were left out.
///
/// What is kept of a stream that is cut is whole lines only, so that no
/// text from the middle of a line is ever shown as a line of its own: a
/// reader that looks for a line that starts in some way must not find one
/// the stream never had. The first part ends after its last line break and
/// the last part starts after its first one; a part without a line break is
/// left out whole. A line break is one byte in UTF-8 and part of no other
/// character, so a stream that is UTF-8 stays UTF-8.
struct FirstAndLast {
    cap: usize,
    first: Vec<u8>,
    last: VecDeque<u8>,
    left_out: u64,
    last_byte_left_out: Option<u8>,
}

const LINE_BREAK: u8 = b'\n';

impl FirstAndLast {
    fn of_at_most(cap: usize) -> Self {
        Self {
            cap,
            first: Vec::new(),
            last: VecDeque::new(),
            left_out: 0,
            last_byte_left_out: None,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let most_of_the_last = self.cap / 2;
        let most_of_the_first = self.cap - most_of_the_last;
        let (to_first, to_last) =
            bytes.split_at(bytes.len().min(most_of_the_first - self.first.len()));
        self.first.extend_from_slice(to_first);
        self.last.extend(to_last);
        let too_many = self.last.len().saturating_sub(most_of_the_last);
        if let Some(byte) = self.last.drain(..too_many).next_back() {
            self.last_byte_left_out = Some(byte);
        }
        self.left_out += too_many as u64;
    }

    fn with_a_line_for_what_was_left_out(mut self) -> Vec<u8> {
        if self.left_out == 0 {
            self.first.extend(self.last);
            return self.first;
        }
        let whole_lines_of_the_first = self
            .first
            .iter()
            .rposition(|byte| *byte == LINE_BREAK)
            .map_or(0, |line_break| line_break + 1);
        let partial_line_of_the_last = if self.last_byte_left_out == Some(LINE_BREAK) {
            0
        } else {
            self.last
                .iter()
                .position(|byte| *byte == LINE_BREAK)
                .map_or(self.last.len(), |line_break| line_break + 1)
        };
        let left_out = self.left_out
            + (self.first.len() - whole_lines_of_the_first) as u64
            + partial_line_of_the_last as u64;
        self.first.truncate(whole_lines_of_the_first);
        self.first
            .extend_from_slice(left_out_line(left_out, self.cap).as_bytes());
        self.first
            .extend(self.last.into_iter().skip(partial_line_of_the_last));
        self.first
    }
}

/// The line that stands in a kept stderr for the bytes that were left out.
pub fn left_out_line(left_out: u64, cap: usize) -> String {
    let bytes = if left_out == 1 { "byte" } else { "bytes" };
    format!(
        "[pg-migration-lint: {left_out} {bytes} of stderr left out here. At most {} is kept: \
         whole lines from its start and from its end]\n",
        size_in_words(cap)
    )
}

/// `bytes` as a size: in MiB or KiB when it is a whole number of them.
pub fn size_in_words(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * KIB;
    if bytes >= MIB && bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else if bytes >= KIB && bytes.is_multiple_of(KIB) {
        format!("{} KiB", bytes / KIB)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept_of(cap: usize, pieces: &[&[u8]]) -> String {
        let mut kept = FirstAndLast::of_at_most(cap);
        for piece in pieces {
            kept.push(piece);
        }
        String::from_utf8(kept.with_a_line_for_what_was_left_out())
            .expect("what is kept of UTF-8 is UTF-8")
    }

    #[test]
    fn stream_within_the_cap_is_kept_whole_and_gets_no_line() {
        assert_eq!(
            kept_of(10, &[b"01234", b"56789"]),
            "0123456789",
            "also without a line break at its end"
        );
    }

    #[rstest::rstest]
    #[case::pushed_at_once(&[b"ab\ncd\nef\ngh\nij\nkl\n".as_slice()])]
    #[case::pushed_in_pieces(&[b"ab\nc".as_slice(), b"d\nef\ngh\n", b"i", b"j\nkl\n"])]
    fn stream_over_the_cap_keeps_its_first_and_last_lines_around_a_line(#[case] pieces: &[&[u8]]) {
        assert_eq!(
            kept_of(12, pieces),
            format!("ab\ncd\n{}ij\nkl\n", left_out_line(6, 12))
        );
    }

    #[test]
    fn text_from_the_middle_of_a_line_is_never_kept_as_a_line_of_its_own() {
        let stream = b"first\nan unfinished line that goes on, Error: FORGED\nlast\n";
        let cap = 38;
        assert!(stream[stream.len() - cap / 2..].starts_with(b"Error: FORGED\n"));

        let kept = kept_of(cap, &[stream]);

        assert_eq!(kept, format!("first\n{}last\n", left_out_line(47, 38)));
        assert!(
            kept.lines().all(|line| !line.starts_with("Error")),
            "{kept}"
        );
    }

    #[test]
    fn last_part_that_starts_right_after_a_line_break_is_kept_from_its_first_byte() {
        assert_eq!(
            kept_of(8, &[b"ab\ncdefg\nhi\n"]),
            format!("ab\n{}hi\n", left_out_line(6, 8))
        );
        assert_eq!(
            kept_of(8, &[b"ab\ncdef\nghi\n"]),
            format!("ab\n{}ghi\n", left_out_line(5, 8))
        );
    }

    #[test]
    fn part_without_a_line_break_is_left_out_whole() {
        assert_eq!(kept_of(8, &[b"0123456789abcdef"]), left_out_line(16, 8));
    }

    #[test]
    fn stream_of_two_byte_characters_cut_inside_one_stays_utf8() {
        let line = "åäöåäöåäö\n";
        let stream = line.repeat(40);

        let kept = kept_of(101, &[stream.as_bytes()]);

        assert!(kept.starts_with(line) && kept.ends_with(line), "{kept}");
        assert!(!kept.contains(char::REPLACEMENT_CHARACTER), "{kept}");
        assert!(
            kept.lines()
                .all(|kept_line| kept_line == line.trim_end() || kept_line.starts_with('[')),
            "{kept}"
        );
    }

    #[test]
    fn one_byte_left_out_is_named_in_the_singular() {
        assert_eq!(
            left_out_line(1, 1024),
            "[pg-migration-lint: 1 byte of stderr left out here. At most 1 KiB is kept: whole \
             lines from its start and from its end]\n"
        );
        assert!(left_out_line(2, 1024).starts_with("[pg-migration-lint: 2 bytes of stderr "));
    }

    #[test]
    fn stream_far_over_the_cap_never_holds_more_than_the_cap() {
        let mut kept = FirstAndLast::of_at_most(1024);
        for _ in 0..64 {
            kept.push(&[b'x'; 4096]);
            assert!(kept.first.len() + kept.last.len() <= 1024);
        }

        assert_eq!(kept.left_out, 64 * 4096 - 1024);
    }

    #[rstest::rstest]
    #[case(128 * 1024 * 1024, "128 MiB")]
    #[case(1024 * 1024, "1 MiB")]
    #[case(4096, "4 KiB")]
    #[case(1500, "1500 bytes")]
    #[case(0, "0 bytes")]
    fn size_is_named_in_the_largest_unit_that_divides_it(
        #[case] bytes: usize,
        #[case] words: &str,
    ) {
        assert_eq!(size_in_words(bytes), words);
    }

    #[test]
    fn reader_stops_at_the_first_byte_over_the_cap() {
        assert_eq!(
            read_up_to(&b"0123456789"[..], 10).expect("read"),
            Some(b"0123456789".to_vec())
        );
        assert_eq!(read_up_to(&b"0123456789a"[..], 10).expect("read"), None);
    }

    /// Every child here ends by itself within [`A_CHILD_SLEEPS`] seconds,
    /// and no test reads what a child printed before a timeout: when a
    /// shell gets to print is up to the scheduler.
    #[cfg(unix)]
    mod with_a_shell_as_the_child {
        use super::super::*;

        const NEVER_REACHED: Duration = Duration::from_secs(120);
        const A_FRACTION_OF_A_SECOND: Duration = Duration::from_millis(300);
        const SLEEP_FAR_PAST_THE_TIMEOUT: &str = "exec sleep 20";
        /// Also on a machine that is busy with many copies of these tests,
        /// where a reader is not run the moment its pipe closes.
        const LONG_ENOUGH_TO_READ_A_CLOSED_PIPE_TO_ITS_END: Duration = Duration::from_secs(4);
        const LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF: Duration = Duration::from_secs(10);

        fn limits(timeout: Duration) -> Limits {
            Limits {
                timeout,
                stdout_cap: 256 * 1024,
                stderr_cap: 16 * 1024,
                wait_for_output_after_exit: NEVER_REACHED,
            }
        }

        const BYTES_OF_THE_LARGE_FILE: usize = 300 * 1024;
        const PRINT_THE_LARGE_FILE: &str = "cat \"$1\"";

        struct Run {
            ran: Ran,
            took: Duration,
        }

        /// Runs `script` in a shell whose `$1` is a file of
        /// [`BYTES_OF_THE_LARGE_FILE`] bytes, one line of `x`.
        fn run_shell(script: &str, limits: &Limits) -> Run {
            let mut large_file = tempfile::NamedTempFile::new().expect("temp file");
            let mut line = vec![b'x'; BYTES_OF_THE_LARGE_FILE];
            line[BYTES_OF_THE_LARGE_FILE - 1] = LINE_BREAK;
            std::io::Write::write_all(&mut large_file, &line).expect("write the large file");
            let mut command = Command::new("sh");
            command.args(["-c", script, "sh"]).arg(large_file.path());
            let started = Instant::now();
            let ran = run_keeping_the_readers(&mut command, limits);
            Run {
                ran,
                took: started.elapsed(),
            }
        }

        fn readers_end_within(readers: &Readers, patience: Duration) -> bool {
            let deadline = Deadline::after(patience);
            while deadline.time_left().is_some() && !readers.iter().all(JoinHandle::is_finished) {
                std::thread::sleep(Duration::from_millis(10));
            }
            readers.len() == 2 && readers.iter().all(JoinHandle::is_finished)
        }

        /// Whether the child of `ran` is still a process of this one, as a
        /// zombie that was not waited for or as one that still runs.
        #[cfg(target_os = "linux")]
        fn child_is_still_a_process_of_this_one(ran: &Ran) -> bool {
            let child_id = ran.child_id.expect("the child was started");
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{child_id}/stat")) else {
                return false;
            };
            let after_the_name = stat.rsplit_once(") ").map_or("", |(_, rest)| rest);
            let parent_id = after_the_name.split(' ').nth(1);
            parent_id == Some(std::process::id().to_string().as_str())
        }

        #[test]
        fn child_that_exits_within_its_limits_is_read_as_command_output_reads_it() {
            let script = "printf out; printf err >&2; exit 7";

            let run = run_shell(script, &limits(NEVER_REACHED));

            let output = run.ran.result.expect("the child stays within its limits");
            let expected = Command::new("sh")
                .args(["-c", script])
                .output()
                .expect("sh runs");
            assert_eq!(
                (output.status, output.stdout, output.stderr),
                (expected.status, expected.stdout, expected.stderr)
            );
        }

        #[test]
        fn child_is_started_with_stdin_closed() {
            let run = run_shell("cat; echo done", &limits(NEVER_REACHED));

            assert_eq!(run.ran.result.expect("cat reads nothing").stdout, b"done\n");
        }

        #[rstest::rstest]
        #[case::with_its_pipes_open("exec sleep 20")]
        #[case::after_printing("echo started >&2; echo started; exec sleep 20")]
        #[case::with_stdout_closed("exec sleep 20 >&-")]
        #[case::with_stdout_and_stderr_closed("exec sleep 20 >&- 2>&-")]
        #[case::after_filling_stderr("cat \"$1\" >&2; exec sleep 20")]
        fn child_that_sleeps_past_the_timeout_is_killed_and_its_readers_end(#[case] script: &str) {
            let run = run_shell(script, &limits(A_FRACTION_OF_A_SECOND));

            assert!(
                matches!(run.ran.result, Err(Failure::TimedOut { .. })),
                "{:?}",
                run.ran.result
            );
            assert!(
                run.took < LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF,
                "{:?}",
                run.took
            );
            assert!(readers_end_within(
                &run.ran.readers,
                LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF
            ));
        }

        #[cfg(target_os = "linux")]
        #[rstest::rstest]
        #[case::at_the_timeout(SLEEP_FAR_PAST_THE_TIMEOUT, A_FRACTION_OF_A_SECOND)]
        #[case::over_the_stdout_cap("cat \"$1\"; exec sleep 20", NEVER_REACHED)]
        #[case::that_exited_by_itself("exit 3", NEVER_REACHED)]
        fn child_is_reaped(#[case] script: &str, #[case] timeout: Duration) {
            let run = run_shell(script, &limits(timeout));

            assert!(
                !child_is_still_a_process_of_this_one(&run.ran),
                "{:?}",
                run.ran.result
            );
        }

        #[test]
        fn child_whose_stdout_passes_the_cap_is_killed_with_what_it_printed_on_stderr_before() {
            let run = run_shell(
                &format!("echo before >&2; {PRINT_THE_LARGE_FILE}; {SLEEP_FAR_PAST_THE_TIMEOUT}"),
                &limits(NEVER_REACHED),
            );

            assert!(
                matches!(
                    &run.ran.result,
                    Err(Failure::StdoutPassedItsCap { stderr }) if stderr == b"before\n"
                ),
                "{:?}",
                run.ran.result
            );
            assert!(
                run.took < LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF,
                "{:?}",
                run.took
            );
            assert!(readers_end_within(
                &run.ran.readers,
                LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF
            ));
        }

        #[test]
        fn stdout_of_exactly_the_cap_is_kept() {
            let limits = Limits {
                stdout_cap: 4096,
                ..limits(NEVER_REACHED)
            };

            let run = run_shell("head -c 4096 \"$1\"", &limits);

            assert_eq!(run.ran.result.expect("at the cap").stdout.len(), 4096);
        }

        #[test]
        fn stderr_over_its_cap_is_drained_and_cut_in_the_middle_while_stdout_is_read() {
            let run = run_shell(
                &format!(
                    "echo first-line >&2; {PRINT_THE_LARGE_FILE} >&2; echo last-line >&2; \
                     printf the-json"
                ),
                &limits(NEVER_REACHED),
            );

            let output = run.ran.result.expect("stderr over its cap is no failure");
            assert!(output.status.success());
            assert_eq!(output.stdout, b"the-json");
            assert_eq!(
                String::from_utf8_lossy(&output.stderr),
                format!(
                    "first-line\n{}last-line\n",
                    left_out_line(BYTES_OF_THE_LARGE_FILE as u64, 16 * 1024)
                )
            );
        }

        #[test]
        fn stdout_larger_than_a_pipe_is_read_while_stderr_is_open() {
            let limits = Limits {
                stdout_cap: 512 * 1024,
                ..limits(NEVER_REACHED)
            };

            let run = run_shell(&format!("{PRINT_THE_LARGE_FILE}; echo end >&2"), &limits);

            let output = run.ran.result.expect("under the cap");
            assert_eq!(output.stdout.len(), BYTES_OF_THE_LARGE_FILE);
            assert_eq!(output.stderr, b"end\n");
        }

        #[test]
        fn child_whose_own_child_keeps_the_pipes_open_does_not_hold_the_caller_past_the_timeout() {
            let run = run_shell("sleep 20 & wait", &limits(A_FRACTION_OF_A_SECOND));

            assert!(
                matches!(run.ran.result, Err(Failure::TimedOut { .. })),
                "{:?}",
                run.ran.result
            );
            assert!(
                run.took < LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF,
                "{:?}",
                run.took
            );
        }

        #[test]
        fn child_that_exited_while_its_own_child_keeps_the_pipes_open_is_reported_as_exited() {
            let limits = Limits {
                wait_for_output_after_exit: A_FRACTION_OF_A_SECOND,
                ..limits(NEVER_REACHED)
            };

            let run = run_shell("sleep 20 & exit 0", &limits);

            assert!(
                matches!(
                    &run.ran.result,
                    Err(Failure::OutputHeldOpen { status, stderr })
                        if status.success() && stderr.is_empty()
                ),
                "{:?}",
                run.ran.result
            );
            assert!(
                run.took < LONG_BEFORE_THE_CHILD_ENDS_BY_ITSELF,
                "{:?}",
                run.took
            );
        }

        #[test]
        fn stderr_read_to_its_end_is_kept_when_stdout_is_the_pipe_held_open() {
            let limits = Limits {
                wait_for_output_after_exit: LONG_ENOUGH_TO_READ_A_CLOSED_PIPE_TO_ITS_END,
                ..limits(NEVER_REACHED)
            };

            let run = run_shell("echo why >&2; sleep 20 2>&- & exit 4", &limits);

            assert!(
                matches!(
                    &run.ran.result,
                    Err(Failure::OutputHeldOpen { status, stderr })
                        if status.code() == Some(4) && stderr == b"why\n"
                ),
                "{:?}",
                run.ran.result
            );
        }

        #[test]
        fn child_that_exited_is_read_to_the_end_of_what_its_own_child_prints_in_time() {
            let run = run_shell("(sleep 1; echo late) & exit 0", &limits(NEVER_REACHED));

            assert_eq!(
                run.ran.result.expect("the pipes close in time").stdout,
                b"late\n"
            );
        }

        #[test]
        fn program_that_does_not_exist_is_not_started() {
            let ran = run_keeping_the_readers(
                &mut Command::new("no-such-program-for-pg-migration-lint-tests"),
                &limits(NEVER_REACHED),
            );

            assert!(
                matches!(
                    &ran.result,
                    Err(Failure::NotStarted(error))
                        if error.kind() == std::io::ErrorKind::NotFound
                ),
                "{:?}",
                ran.result
            );
        }

        #[test]
        fn timeout_longer_than_the_clock_can_count_is_no_timeout() {
            let run = run_shell("printf out", &limits(Duration::MAX));

            assert_eq!(run.ran.result.expect("the child exits").stdout, b"out");
        }
    }
}
