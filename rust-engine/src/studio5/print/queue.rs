//! The print queue. The jobs and their PDF files stay on the disk between two sessions.
//!
//! The folder has the file `queue.json` and one file `job-000012.pdf` for each job that is
//! not finished. The numbers of the jobs count up and do not depend on the time. Each change
//! reads the file again before it writes, so a second window sees the jobs of the first one.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::cups::{Backend, RemoteState, Submission};
use super::ipp::Endpoint;
use crate::io_policy::IoPolicy;

/// Finished jobs that the history keeps.
const HISTORY: usize = 200;
const MAX_JOBS: usize = 5000;

super::paper::keyed_enum!(
    JobState {
        /// In the queue. The queue sends it when it has a printer and is not paused.
        Waiting = "waiting",
        Held = "held",
        /// The print server has the job.
        Printing = "printing",
        Done = "done",
        Failed = "failed",
        Cancelled = "cancelled",
    }
);

impl JobState {
    pub fn is_finished(self) -> bool {
        matches!(self, JobState::Done | JobState::Cancelled)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: u64,
    pub title: String,
    pub state: JobState,
    /// Empty when the user did not choose a printer yet.
    pub printer: String,
    pub copies: u32,
    pub pages: usize,
    pub paper: String,
    /// Paper size in 1/100 mm.
    pub media: (i32, i32),
    pub sides: String,
    pub color_mode: String,
    pub bytes: usize,
    /// The PDF file. A finished job has no file.
    pub spool: PathBuf,
    /// The reason of a failure, or a message of the printer.
    pub message: String,
    pub attempts: u32,
    /// The job identifier of the print server.
    pub remote: String,
}

impl Job {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "title": self.title, "state": self.state.key(), "printer": self.printer, "copies": self.copies,
            "pages": self.pages, "paper": self.paper, "mediaWidth": self.media.0, "mediaHeight": self.media.1,
            "sides": self.sides, "colorMode": self.color_mode, "bytes": self.bytes, "path": self.spool.display().to_string(),
            "message": self.message, "attempts": self.attempts, "remote": self.remote,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let number = |k: &str| v[k].as_u64().unwrap_or(0);
        Some(Self {
            id: v["id"].as_u64().filter(|n| *n > 0 && *n < u64::MAX / 2)?,
            title: text("title"),
            state: JobState::from_key(v["state"].as_str()?)?,
            printer: text("printer"),
            copies: number("copies").clamp(1, 999) as u32,
            pages: number("pages") as usize,
            paper: text("paper"),
            media: (number("mediaWidth").min(1 << 30) as i32, number("mediaHeight").min(1 << 30) as i32),
            sides: text("sides"),
            color_mode: text("colorMode"),
            bytes: number("bytes") as usize,
            spool: PathBuf::from(text("path")),
            message: text("message"),
            attempts: number("attempts").min(u32::MAX as u64) as u32,
            remote: text("remote"),
        })
    }
}

/// The facts of a new job.
#[derive(Clone, Debug)]
pub struct NewJob {
    pub title: String,
    pub printer: String,
    pub copies: u32,
    pub pages: usize,
    pub paper: String,
    pub media: (i32, i32),
    pub sides: String,
    pub color_mode: String,
    pub held: bool,
}

/// The jobs in memory, and the folder of the queue.
#[derive(Clone, Debug, Default)]
pub struct Queue {
    pub jobs: Vec<Job>,
    pub paused: bool,
    next_id: u64,
    /// The folder. `None` means the folder of the application.
    pub folder: Option<PathBuf>,
    /// The print server. `None` means the server of the system.
    pub server: Option<Endpoint>,
}

/// The folder for the state of the application. A confined session uses its write folder.
pub fn default_folder(io: &IoPolicy) -> PathBuf {
    if io.is_confined() {
        return io.default_output("spool");
    }
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_STATE_HOME").or_else(|| var("HOME").map(|h| h.join(".local/state")))
    };
    base.map_or_else(|| io.default_output("rattlecraft-print"), |b| b.join("rattlecraft").join("print"))
}

impl Queue {
    pub fn folder(&self, io: &IoPolicy) -> PathBuf {
        self.folder.clone().unwrap_or_else(|| default_folder(io))
    }

    fn spool_name(id: u64) -> String {
        format!("job-{id:06}.pdf")
    }

    /// Reads the queue from the disk. A session that cannot read the folder keeps its own
    /// jobs in memory.
    pub fn reload(&mut self, io: &IoPolicy) {
        let folder = self.folder(io);
        let Ok(files) = io.read_dir(&folder) else { return };
        let read = io.read(folder.join("queue.json")).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok()).filter(|v| v["jobs"].is_array());
        if let Some(v) = &read {
            self.paused = v["paused"].as_bool().unwrap_or(false);
            self.jobs = v["jobs"].as_array().into_iter().flatten().take(MAX_JOBS).filter_map(Job::from_json).collect();
            self.next_id = v["nextId"].as_u64().unwrap_or(1).min(u64::MAX / 2);
        }
        // A damaged or missing file must not lead to a number that a file on the disk has already.
        let on_disk = files.iter().filter_map(|f| f.file_name()?.to_str()?.strip_prefix("job-")?.strip_suffix(".pdf")?.parse::<u64>().ok());
        let used = on_disk.chain(self.jobs.iter().map(|j| j.id)).filter(|n| *n < u64::MAX / 2).max().unwrap_or(0);
        self.next_id = self.next_id.max(used + 1);
    }

    pub fn save(&mut self, io: &IoPolicy) -> Result<(), String> {
        let mut extra = self.jobs.iter().filter(|j| j.state.is_finished()).count().saturating_sub(HISTORY);
        self.jobs.retain(|j| {
            let drop = extra > 0 && j.state.is_finished();
            extra -= drop as usize;
            !drop
        });
        let v = json!({
            "version": 1, "paused": self.paused, "nextId": self.next_id.max(1),
            "jobs": self.jobs.iter().map(Job::to_json).collect::<Vec<_>>(),
        });
        io.write(self.folder(io).join("queue.json"), v.to_string().as_bytes()).map(|_| ())
    }

    pub fn job(&self, id: u64) -> Result<&Job, String> {
        self.jobs.iter().find(|j| j.id == id).ok_or_else(|| format!("The queue has no job {id}"))
    }

    fn job_mut(&mut self, id: u64) -> Result<&mut Job, String> {
        self.jobs.iter_mut().find(|j| j.id == id).ok_or_else(|| format!("The queue has no job {id}"))
    }

    /// Writes the PDF file into the folder and adds the job. Returns the number of the job.
    pub fn add(&mut self, io: &IoPolicy, new: NewJob, pdf: &[u8]) -> Result<u64, String> {
        self.reload(io);
        if self.jobs.len() >= MAX_JOBS {
            return Err(format!("The print queue is full. The limit is {MAX_JOBS} jobs"));
        }
        let id = self.next_id.max(1);
        let spool = io.write(self.folder(io).join(Self::spool_name(id)), pdf)?;
        self.next_id = id + 1;
        self.jobs.push(Job {
            id,
            title: new.title,
            state: if new.held { JobState::Held } else { JobState::Waiting },
            printer: new.printer,
            copies: new.copies.clamp(1, 999),
            pages: new.pages,
            paper: new.paper,
            media: new.media,
            sides: new.sides,
            color_mode: new.color_mode,
            bytes: pdf.len(),
            spool: spool.clone(),
            message: String::new(),
            attempts: 0,
            remote: String::new(),
        });
        if let Err(e) = self.save(io) {
            self.jobs.pop();
            let _ = io.remove_file(&spool);
            return Err(e);
        }
        Ok(id)
    }

    pub fn set_paused(&mut self, io: &IoPolicy, paused: bool) -> Result<(), String> {
        self.reload(io);
        self.paused = paused;
        self.save(io)
    }

    pub fn hold(&mut self, io: &IoPolicy, id: u64) -> Result<(), String> {
        self.change(io, id, &[JobState::Waiting, JobState::Failed], JobState::Held, "Only a waiting job can be held")
    }

    pub fn release(&mut self, io: &IoPolicy, id: u64) -> Result<(), String> {
        self.change(io, id, &[JobState::Held], JobState::Waiting, "The job is not held")
    }

    /// Puts a failed job in the queue again.
    pub fn retry(&mut self, io: &IoPolicy, id: u64) -> Result<(), String> {
        self.change(io, id, &[JobState::Failed], JobState::Waiting, "Only a failed job can start again")
    }

    fn change(&mut self, io: &IoPolicy, id: u64, from: &[JobState], to: JobState, problem: &str) -> Result<(), String> {
        self.reload(io);
        let j = self.job_mut(id)?;
        if !from.contains(&j.state) {
            return Err(format!("{problem}. The job {id} has the state \"{}\"", j.state.key()));
        }
        (j.state, j.message) = (to, String::new());
        self.save(io)
    }

    /// Chooses the printer of a job that no printer has yet.
    pub fn set_printer(&mut self, io: &IoPolicy, id: u64, printer: &str) -> Result<(), String> {
        self.reload(io);
        let j = self.job_mut(id)?;
        if j.state == JobState::Printing || j.state.is_finished() {
            return Err(format!("The job {id} has the state \"{}\". Its printer cannot change", j.state.key()));
        }
        j.printer = printer.to_string();
        self.save(io)
    }

    /// Moves a job to another place in the list. 0 is the first place.
    pub fn move_to(&mut self, io: &IoPolicy, id: u64, place: usize) -> Result<usize, String> {
        self.reload(io);
        let from = self.jobs.iter().position(|j| j.id == id).ok_or_else(|| format!("The queue has no job {id}"))?;
        let j = self.jobs.remove(from);
        let place = place.min(self.jobs.len());
        self.jobs.insert(place, j);
        self.save(io)?;
        Ok(place)
    }

    /// Cancels a job and removes its PDF file. A job at the print server is cancelled there first.
    pub fn cancel(&mut self, io: &IoPolicy, id: u64, connect: &dyn Fn() -> Result<Box<dyn Backend>, String>) -> Result<(), String> {
        self.reload(io);
        let j = self.job(id)?.clone();
        if j.state.is_finished() {
            return Err(format!("The job {id} has the state \"{}\"", j.state.key()));
        }
        if j.state == JobState::Printing {
            connect()?.cancel(&j.printer, &j.remote)?;
        }
        self.finish(io, id, JobState::Cancelled, String::new());
        self.save(io)
    }

    /// Ends a job. Its PDF file is not necessary any more.
    fn finish(&mut self, io: &IoPolicy, id: u64, state: JobState, message: String) {
        if let Ok(j) = self.job_mut(id) {
            (j.state, j.message) = (state, message);
            // The file can be gone already. The state of the job is correct in both cases.
            let _ = io.remove_file(&j.spool);
        }
    }

    /// Removes the finished jobs from the list. Returns their number.
    pub fn clear_history(&mut self, io: &IoPolicy) -> Result<usize, String> {
        self.reload(io);
        let before = self.jobs.len();
        self.jobs.retain(|j| !j.state.is_finished());
        self.save(io)?;
        Ok(before - self.jobs.len())
    }

    /// Asks the print server for the state of the jobs that it has, and sends the waiting
    /// jobs that have a printer. Returns the number of jobs that it sent.
    pub fn process(&mut self, io: &IoPolicy, connect: &dyn Fn() -> Result<Box<dyn Backend>, String>) -> Result<usize, String> {
        self.reload(io);
        let ready = |q: &Queue| -> Vec<u64> {
            let waiting = q.jobs.iter().filter(|j| j.state == JobState::Waiting && !j.printer.is_empty());
            if q.paused { Vec::new() } else { waiting.map(|j| j.id).collect() }
        };
        let active: Vec<u64> = self.jobs.iter().filter(|j| j.state == JobState::Printing).map(|j| j.id).collect();
        let waiting = ready(self);
        if active.is_empty() && waiting.is_empty() {
            return Ok(0);
        }
        let backend = match connect() {
            Ok(b) => b,
            Err(e) => {
                for id in &waiting {
                    let j = self.job_mut(*id)?;
                    (j.state, j.message) = (JobState::Failed, e.clone());
                }
                self.save(io)?;
                return Err(e);
            }
        };
        for id in active {
            let j = self.job(id)?.clone();
            match backend.state(&j.printer, &j.remote) {
                Ok((RemoteState::Done, m)) => self.finish(io, id, JobState::Done, m),
                Ok((RemoteState::Cancelled, m)) => self.finish(io, id, JobState::Cancelled, m),
                Ok((RemoteState::Failed, m)) => {
                    let j = self.job_mut(id)?;
                    (j.state, j.message) = (JobState::Failed, if m.is_empty() { "The printer stopped the job".into() } else { m });
                }
                Ok((_, m)) | Err(m) => self.job_mut(id)?.message = m,
            }
        }
        let mut sent = 0;
        for id in waiting {
            let j = self.job(id)?.clone();
            let result = io.read(&j.spool).and_then(|data| {
                backend.submit(&Submission {
                    printer: j.printer.clone(),
                    title: j.title.clone(),
                    copies: j.copies,
                    media: j.media,
                    sides: j.sides.clone(),
                    color_mode: j.color_mode.clone(),
                    spool: j.spool.clone(),
                    data,
                })
            });
            let j = self.job_mut(id)?;
            j.attempts += 1;
            match result {
                Ok(remote) => {
                    (j.state, j.remote, j.message) = (JobState::Printing, remote, String::new());
                    sent += 1;
                }
                Err(e) => (j.state, j.message) = (JobState::Failed, e),
            }
        }
        self.save(io)?;
        Ok(sent)
    }

    pub fn to_json(&self, folder: &Path) -> Value {
        json!({
            "paused": self.paused,
            "folder": folder.display().to_string(),
            "jobs": self.jobs.iter().map(Job::to_json).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::cups::Printer;
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<String>>,
        state: RefCell<Option<RemoteState>>,
        fail: RefCell<bool>,
    }

    struct Link(Rc<Fake>);

    impl Backend for Link {
        fn name(&self) -> String {
            "test".into()
        }
        fn printers(&self) -> Result<Vec<Printer>, String> {
            Ok(Vec::new())
        }
        fn submit(&self, job: &Submission) -> Result<String, String> {
            if *self.0.fail.borrow() {
                return Err("no paper".into());
            }
            self.0.log.borrow_mut().push(format!("{} {} {}", job.printer, job.title, job.data.len()));
            Ok(format!("r{}", self.0.log.borrow().len()))
        }
        fn state(&self, _: &str, _: &str) -> Result<(RemoteState, String), String> {
            self.0.state.borrow().map(|s| (s, String::new())).ok_or_else(|| "busy".into())
        }
        fn cancel(&self, _: &str, job: &str) -> Result<(), String> {
            self.0.log.borrow_mut().push(format!("cancel {job}"));
            Ok(())
        }
    }

    struct Setup {
        io: IoPolicy,
        dir: PathBuf,
        fake: Rc<Fake>,
    }

    impl Setup {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rc_queue_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self { io: IoPolicy::unrestricted(), dir, fake: Rc::default() }
        }
        fn queue(&self) -> Queue {
            Queue { folder: Some(self.dir.clone()), ..Queue::default() }
        }
        fn connect(&self) -> impl Fn() -> Result<Box<dyn Backend>, String> + use<> {
            let f = self.fake.clone();
            move || Ok(Box::new(Link(f.clone())) as Box<dyn Backend>)
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn job(title: &str, printer: &str) -> NewJob {
        NewJob {
            title: title.into(),
            printer: printer.into(),
            copies: 2,
            pages: 1,
            paper: "A4".into(),
            media: (21000, 29700),
            sides: "one-sided".into(),
            color_mode: "auto".into(),
            held: false,
        }
    }

    #[test]
    fn the_jobs_survive_a_new_session() {
        let s = Setup::new("persist");
        let mut q = s.queue();
        assert_eq!(q.add(&s.io, job("Büro 東京", ""), b"%PDF-a").unwrap(), 1);
        assert_eq!(q.add(&s.io, job("two", "P"), b"%PDF-bb").unwrap(), 2);
        q.set_paused(&s.io, true).unwrap();
        let mut other = s.queue();
        other.reload(&s.io);
        assert_eq!((other.jobs.clone(), other.paused), (q.jobs.clone(), true));
        assert_eq!(std::fs::read(&other.jobs[1].spool).unwrap(), b"%PDF-bb");
        // Two windows use the same folder. The second one sees the jobs of the first one.
        assert_eq!(other.add(&s.io, job("three", ""), b"c").unwrap(), 3);
        assert_eq!(q.add(&s.io, job("four", ""), b"d").unwrap(), 4);
        assert_eq!(q.jobs.len(), 4);
    }

    #[test]
    fn a_job_goes_through_all_states() {
        let s = Setup::new("states");
        let connect = s.connect();
        let mut q = s.queue();
        let a = q.add(&s.io, job("a", "P"), b"12345").unwrap();
        let b = q.add(&s.io, NewJob { held: true, ..job("b", "P") }, b"1").unwrap();
        let c = q.add(&s.io, job("c", ""), b"1").unwrap();
        // A held job and a job without a printer stay in the queue.
        assert_eq!(q.process(&s.io, &connect).unwrap(), 1);
        let state = |q: &Queue, id| q.job(id).unwrap().state;
        assert_eq!((state(&q, a), state(&q, b), state(&q, c)), (JobState::Printing, JobState::Held, JobState::Waiting));
        assert_eq!(*s.fake.log.borrow(), ["P a 5"]);
        *s.fake.state.borrow_mut() = Some(RemoteState::Done);
        let spool = q.job(a).unwrap().spool.clone();
        q.process(&s.io, &connect).unwrap();
        assert_eq!(state(&q, a), JobState::Done);
        assert!(!spool.exists(), "a printed job has no file");
        // A failure keeps the file, so the job can start again.
        *s.fake.fail.borrow_mut() = true;
        q.release(&s.io, b).unwrap();
        assert_eq!(q.process(&s.io, &connect).unwrap(), 0);
        let j = q.job(b).unwrap();
        assert_eq!((j.state, j.message.as_str(), j.attempts), (JobState::Failed, "no paper", 1));
        assert!(j.spool.exists());
        *s.fake.fail.borrow_mut() = false;
        q.retry(&s.io, b).unwrap();
        assert_eq!(q.process(&s.io, &connect).unwrap(), 1);
        assert_eq!(q.job(b).unwrap().attempts, 2);
        assert!(q.retry(&s.io, a).is_err() && q.hold(&s.io, a).is_err() && q.release(&s.io, c).is_err());
        q.set_printer(&s.io, c, "Q").unwrap();
        q.set_paused(&s.io, true).unwrap();
        assert_eq!(q.process(&s.io, &connect).unwrap(), 0, "a paused queue sends nothing");
        q.set_paused(&s.io, false).unwrap();
        assert_eq!(q.process(&s.io, &connect).unwrap(), 1);
    }

    #[test]
    fn cancel_removes_the_file_and_the_job_at_the_server() {
        let s = Setup::new("cancel");
        let connect = s.connect();
        let mut q = s.queue();
        let a = q.add(&s.io, job("a", ""), b"1").unwrap();
        let b = q.add(&s.io, job("b", "P"), b"1").unwrap();
        q.process(&s.io, &connect).unwrap();
        for id in [a, b] {
            let file = q.job(id).unwrap().spool.clone();
            assert!(file.exists());
            q.cancel(&s.io, id, &connect).unwrap();
            assert!(!file.exists());
            assert_eq!(q.job(id).unwrap().state, JobState::Cancelled);
            assert!(q.cancel(&s.io, id, &connect).is_err(), "only one time");
        }
        assert_eq!(*s.fake.log.borrow(), ["P b 1", "cancel r1"]);
        assert!(q.cancel(&s.io, 99, &connect).is_err());
        assert_eq!(q.clear_history(&s.io), Ok(2));
        // The next number is new, also after the history is empty.
        assert_eq!(q.add(&s.io, job("c", ""), b"1").unwrap(), 3);
    }

    #[test]
    fn jobs_can_change_their_order() {
        let s = Setup::new("order");
        let mut q = s.queue();
        for t in ["a", "b", "c"] {
            q.add(&s.io, job(t, "P"), b"1").unwrap();
        }
        assert_eq!(q.move_to(&s.io, 3, 0), Ok(0));
        assert_eq!(q.move_to(&s.io, 1, 99), Ok(2));
        assert!(q.move_to(&s.io, 7, 0).is_err());
        q.process(&s.io, &s.connect()).unwrap();
        assert_eq!(*s.fake.log.borrow(), ["P c 1", "P b 1", "P a 1"]);
    }

    #[test]
    fn a_damaged_file_starts_a_new_queue_without_using_a_number_again() {
        let s = Setup::new("damaged");
        let mut q = s.queue();
        for _ in 0..3 {
            q.add(&s.io, job("a", ""), b"1").unwrap();
        }
        let good = std::fs::read(s.dir.join("queue.json")).unwrap();
        for n in 0..good.len() {
            std::fs::write(s.dir.join("queue.json"), &good[..n]).unwrap();
            let mut fresh = s.queue();
            fresh.reload(&s.io);
            assert!(fresh.jobs.is_empty() && fresh.next_id == 4, "{n}");
        }
        for text in ["[]", "{\"jobs\":[{\"id\":-1},7,{\"id\":5,\"state\":\"x\"}],\"nextId\":1e99}", "null"] {
            std::fs::write(s.dir.join("queue.json"), text).unwrap();
            assert_eq!(s.queue().add(&s.io, job("b", ""), b"2").unwrap(), 4);
            std::fs::remove_file(s.dir.join("job-000004.pdf")).unwrap();
        }
    }

    #[test]
    fn the_history_has_a_limit() {
        let s = Setup::new("history");
        let mut q = s.queue();
        q.add(&s.io, job("keep", ""), b"1").unwrap();
        let old = Job { state: JobState::Done, ..q.jobs[0].clone() };
        q.jobs.extend((2..=HISTORY as u64 + 11).map(|id| Job { id, ..old.clone() }));
        q.save(&s.io).unwrap();
        assert_eq!(q.jobs.len(), HISTORY + 1);
        assert_eq!((q.jobs[0].id, q.jobs[1].id), (1, 12), "the oldest finished jobs go first");
    }

    #[test]
    fn a_missing_print_system_makes_the_jobs_fail_with_the_reason() {
        let s = Setup::new("missing");
        let mut q = s.queue();
        let id = q.add(&s.io, job("a", "P"), b"1").unwrap();
        assert_eq!(q.process(&s.io, &|| Err("no system".into())), Err("no system".into()));
        assert_eq!((q.job(id).unwrap().state, q.job(id).unwrap().message.as_str()), (JobState::Failed, "no system"));
    }
}
