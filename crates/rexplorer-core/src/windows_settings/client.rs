//! Side of the interface: keeps the process of [`super::host`] alive and forwards its answers.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after, never, select, unbounded};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::{HOST_ARGUMENT, Order, Reply, Setting, Value};

/// A module that takes longer to answer is stuck.
const PATIENCE: Duration = Duration::from_secs(8);
/// How often a page is read again after a module stopped for no known reason.
const CHANCES: u8 = 3;

/// What the interface hears.
#[derive(Debug, Clone)]
pub enum Event {
    /// Settings of the page that [`Client::show`] numbered.
    Page {
        page: u64,
        settings: Vec<Setting>,
        /// Whether no other one is on its way.
        is_complete: bool,
    },
    /// Windows took a change, or explains why not.
    Done { error: Option<String> },
}

#[derive(Debug, Clone)]
pub struct Client(Sender<Order>);

impl Client {
    /// Follows `settings` from now on, instead of the ones before. The ones of a screen are about
    /// the one at the place `screen`, in the order of their numbers.
    pub fn show(&self, page: u64, settings: Vec<String>, screen: usize) {
        let _ = self.0.send(Order::Show {
            page,
            settings,
            screen,
        });
    }

    pub fn set(&self, handle: u64, value: Value) {
        let _ = self.0.send(Order::Set { handle, value });
    }

    /// Presses the button of an action. What it opens belongs to `window`, 0 for none.
    pub fn invoke(&self, handle: u64, window: u64) {
        let _ = self.0.send(Order::Invoke { handle, window });
    }
}

/// Starts following the settings of Windows. `heard` runs on a thread of its own, and tells
/// whether the interface is still there.
///
/// `program` is this very program, that calls [`super::run_host`] for [`HOST_ARGUMENT`].
#[must_use]
pub fn client(program: PathBuf, heard: impl FnMut(Event) -> bool + Send + 'static) -> Client {
    let (sender, orders) = unbounded();
    std::thread::spawn(move || {
        Keeper {
            program,
            heard,
            blocked: HashSet::new(),
        }
        .serve(&orders);
    });
    Client(sender)
}

struct Keeper<F> {
    program: PathBuf,
    heard: F,
    /// Settings whose module crashed or hung.
    blocked: HashSet<String>,
}

struct Host {
    process: Child,
    orders: ChildStdin,
    replies: Receiver<Reply>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl<F: FnMut(Event) -> bool> Keeper<F> {
    fn serve(&mut self, orders: &Receiver<Order>) {
        let mut host = None;
        let mut shown: Option<(u64, Vec<String>, usize)> = None;
        // Setting being read, and since when its module has been silent.
        let mut working: Option<String> = None;
        let mut waiting: Option<Instant> = None;
        // Whether the user waits for a change, and what is left to try on this page.
        let mut is_changing = false;
        let mut chances = CHANCES;
        loop {
            let silence = waiting.map_or_else(never, |since| {
                after(PATIENCE.saturating_sub(since.elapsed()))
            });
            let replies = host
                .as_ref()
                .map_or_else(never, |host: &Host| host.replies.clone());
            let is_lost = select! {
                recv(orders) -> order => {
                    let Ok(order) = order else { return };
                    if let Order::Show { page, settings, screen } = &order {
                        // Modules that already follow a screen are slow to follow another one.
                        let is_other_screen = shown.as_ref().is_some_and(|(_, former, place)| {
                            former == settings && place != screen
                        });
                        shown = Some((*page, settings.clone(), *screen));
                        // What the former page was waiting for no longer matters.
                        if waiting.is_some() || is_other_screen {
                            host = None;
                        }
                    }
                    waiting = Some(Instant::now());
                    is_changing = !matches!(order, Order::Show { .. });
                    chances = CHANCES;
                    if host.is_none() {
                        host = self.start();
                        if !matches!(order, Order::Show { .. }) {
                            // Its handles died with the former process.
                            (self.heard)(Event::Done { error: Some(String::new()) });
                            self.send_page(&mut host, shown.as_ref());
                            continue;
                        }
                    }
                    if let Order::Show { .. } = order {
                        working = None;
                        self.send_page(&mut host, shown.as_ref())
                    } else {
                        !host.as_mut().is_some_and(|host| host.send(&order))
                    }
                }
                recv(replies) -> reply => match reply {
                    Ok(Reply::Working(id)) => {
                        working = Some(id);
                        waiting = Some(Instant::now());
                        false
                    }
                    Ok(Reply::Page { page, settings, is_complete }) => {
                        working = None;
                        waiting = None;
                        if !(self.heard)(Event::Page { page, settings, is_complete }) {
                            return;
                        }
                        false
                    }
                    Ok(Reply::Done { error, .. }) => {
                        waiting = None;
                        is_changing = false;
                        if !(self.heard)(Event::Done { error }) {
                            return;
                        }
                        false
                    }
                    Err(_) => true,
                },
                recv(silence) -> _ => true,
            };
            if is_lost {
                host = None;
                waiting = None;
                if let Some(id) = working.take() {
                    tracing::warn!(id, "A module of the Windows settings stopped");
                    self.blocked.insert(id);
                    host = self.start();
                    waiting = Some(Instant::now());
                    self.send_page(&mut host, shown.as_ref());
                    continue;
                }
                if std::mem::take(&mut is_changing) {
                    (self.heard)(Event::Done {
                        error: Some(String::new()),
                    });
                }
                // The page on screen has handles of the former process.
                if chances > 0 {
                    chances -= 1;
                    host = self.start();
                    waiting = Some(Instant::now());
                    self.send_page(&mut host, shown.as_ref());
                }
            }
        }
    }

    /// Asks for the page on screen, without what cannot be read. Tells whether the process is lost.
    fn send_page(
        &self,
        host: &mut Option<Host>,
        shown: Option<&(u64, Vec<String>, usize)>,
    ) -> bool {
        let Some((page, settings, screen)) = shown else {
            return false;
        };
        let settings = settings
            .iter()
            .filter(|id| !self.blocked.contains(*id))
            .cloned()
            .collect();
        let order = Order::Show {
            page: *page,
            settings,
            screen: *screen,
        };
        !host.as_mut().is_some_and(|host| host.send(&order))
    }

    fn start(&self) -> Option<Host> {
        let mut process = Command::new(&self.program)
            .arg(HOST_ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .inspect_err(|err| tracing::error!(%err, "Could not start the settings process"))
            .ok()?;
        let orders = process.stdin.take()?;
        let output = process.stdout.take()?;
        let (sender, replies) = unbounded();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                // A module may print something of its own.
                if let Ok(reply) = serde_json::from_str(&line)
                    && sender.send(reply).is_err()
                {
                    break;
                }
            }
        });
        Some(Host {
            process,
            orders,
            replies,
        })
    }
}

impl Host {
    fn send(&mut self, order: &Order) -> bool {
        if matches!(order, Order::Invoke { .. }) {
            // What opens would otherwise stay behind this window.
            // SAFETY: only hands over the right to come forward.
            let _ = unsafe { AllowSetForegroundWindow(self.process.id()) };
        }
        serde_json::to_vec(order).is_ok_and(|mut line| {
            line.push(b'\n');
            self.orders
                .write_all(&line)
                .and_then(|()| self.orders.flush())
                .is_ok()
        })
    }
}
