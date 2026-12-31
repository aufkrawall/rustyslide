//! Backlight of built-in (laptop) panels, which Windows exposes over WMI instead of DDC/CI.
//!
//! WMI calls can hang in a driver and most have no timeout, so the app makes them all on a thread
//! of their own. Nothing here blocks the caller for longer than it asks for.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::ERROR_TIMEOUT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_ARRAY, VT_BSTR, VT_UI1};
use windows::Win32::System::Wmi::*;
use windows::core::{BSTR, Error, HRESULT, HSTRING, Result};

/// Bounds each wait for a query result. Generous, since the provider can start slowly after boot and
/// only the WMI thread waits.
const QUERY_TIMEOUT_MS: i32 = 30_000;

pub struct Panel {
    /// PnP instance, comparable with [`instance_from_device_path`].
    pub instance: String,
    /// 0..=100
    pub level: u8,
    /// The percentages the panel supports.
    steps: Vec<u8>,
    path: String,
}

impl Panel {
    /// Queues the change for the WMI thread.
    pub fn set(&self, percent: u8, complete: WriteCallback) -> std::result::Result<(), String> {
        let level = nearest(&self.steps, percent);
        SERVICE
            .get()
            .ok_or_else(|| "WMI service unavailable".to_owned())?
            .set(&self.path, level, complete)
    }

    /// The percentages the panel supports; empty when the list was unreadable.
    pub fn steps(&self) -> &[u8] {
        &self.steps
    }
}

pub type WriteCallback = Box<dyn FnOnce(std::result::Result<u8, String>) + Send>;

/// The outcome of a scan.
#[derive(Default)]
pub struct Found {
    pub panels: Vec<Panel>,
    /// Why instances were left out.
    pub skipped: Vec<Error>,
}

impl Found {
    /// One unreadable instance does not cost the others.
    fn collect(results: impl IntoIterator<Item = Result<Panel>>) -> Self {
        let mut found = Self::default();
        for result in results {
            match result {
                Ok(panel) => found.panels.push(panel),
                Err(e) => found.skipped.push(e),
            }
        }
        found
    }
}

static SERVICE: OnceLock<Service> = OnceLock::new();

/// Scans on the WMI thread and waits up to `wait`. `None` means the scan is still running: `on_late`
/// is called from the WMI thread once its result is ready, and the next call returns that result.
/// The first call's `on_late` stays in use.
pub fn panels(wait: Duration, on_late: fn()) -> Option<Result<Found>> {
    SERVICE
        .get_or_init(|| Service::start(WmiProvider::default, on_late))
        .scan(wait)
}

/// What the WMI thread runs; tests replace it.
trait Provider {
    fn scan(&mut self) -> Result<Found>;
    fn set(&mut self, path: &str, level: u8) -> std::result::Result<(), String>;
}

#[derive(Default)]
struct WmiProvider {
    set_brightness: Option<Method>,
}

impl Provider for WmiProvider {
    fn scan(&mut self) -> Result<Found> {
        let (found, method) = query()?;
        if method.is_some() {
            self.set_brightness = method;
        }
        Ok(found)
    }

    fn set(&mut self, path: &str, level: u8) -> std::result::Result<(), String> {
        let method = self
            .set_brightness
            .as_ref()
            .ok_or("WMI brightness method unavailable")?;
        let reply = method
            .call(&BSTR::from(path), &brightness_args(level))
            .map_err(|e| format!("WMI call failed ({:?})", e.code()))?;
        // Only a declared output carries a status; a void method succeeds with the call itself.
        let status = method.returns_value.then(|| {
            reply
                .as_ref()
                .ok_or_else(|| "WMI brightness method returned no result".to_owned())
                .and_then(|reply| {
                    let value = get(reply, "ReturnValue")
                        .map_err(|e| format!("WMI result unavailable ({:?})", e.code()))?;
                    u32::try_from(&value)
                        .map_err(|e| format!("invalid WMI result ({:?})", e.code()))
                })
        });
        write_outcome(method.returns_value, status)
    }
}

/// The outcome of a brightness write. Microsoft documents a numeric `ReturnValue`, but the
/// installed provider can declare the method void; a call without a COM error then succeeded
/// and there is no status to read.
fn write_outcome(
    returns_value: bool,
    status: Option<std::result::Result<u32, String>>,
) -> std::result::Result<(), String> {
    match (returns_value, status) {
        (false, _) => Ok(()),
        (true, Some(Ok(0))) => Ok(()),
        (true, Some(Ok(status))) => Err(format!("WMI brightness status {status}")),
        (true, Some(Err(error))) => Err(error),
        (true, None) => Err("WMI brightness method returned no result".to_owned()),
    }
}

enum Job {
    Scan,
    Set {
        path: String,
        level: u8,
        complete: WriteCallback,
    },
}

enum Scan {
    Idle,
    /// `late`: the caller gave up waiting.
    Running {
        late: bool,
    },
    Done(Result<Found>),
}

#[derive(Clone)]
struct Slot(Arc<(Mutex<Scan>, Condvar)>);

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Scan> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Service {
    jobs: Sender<Job>,
    slot: Slot,
}

impl Service {
    fn start<P: Provider>(provider: impl FnOnce() -> P + Send + 'static, on_late: fn()) -> Self {
        let (jobs, queue) = channel();
        let slot = Slot(Arc::new((Mutex::new(Scan::Idle), Condvar::new())));
        let thread_slot = slot.clone();
        std::thread::spawn(move || serve(provider(), &queue, &thread_slot, on_late));
        Self { jobs, slot }
    }

    fn scan(&self, wait: Duration) -> Option<Result<Found>> {
        let mut scan = self.slot.lock();
        match &*scan {
            // Already waited for in vain; a stuck provider must not cost the wait every time.
            Scan::Running { .. } => return None,
            Scan::Idle => {
                *scan = Scan::Running { late: false };
                let _ = self.jobs.send(Job::Scan);
                let running = |s: &mut Scan| matches!(s, Scan::Running { .. });
                scan = match self.slot.0.1.wait_timeout_while(scan, wait, running) {
                    Ok((guard, _)) => guard,
                    Err(e) => e.into_inner().0,
                };
            }
            Scan::Done(_) => {}
        }
        match std::mem::replace(&mut *scan, Scan::Idle) {
            Scan::Done(result) => Some(result),
            _ => {
                *scan = Scan::Running { late: true };
                None
            }
        }
    }

    fn set(
        &self,
        path: &str,
        level: u8,
        complete: WriteCallback,
    ) -> std::result::Result<(), String> {
        self.jobs
            .send(Job::Set {
                path: path.to_owned(),
                level,
                complete,
            })
            .map_err(|_| "WMI worker stopped".to_owned())
    }
}

/// Levels queued while a call is in flight collapse into the newest one per panel.
fn serve(mut provider: impl Provider, queue: &Receiver<Job>, slot: &Slot, on_late: fn()) {
    fn flush(provider: &mut impl Provider, levels: &mut Vec<(String, u8, WriteCallback)>) {
        for (path, level, complete) in levels.drain(..) {
            complete(provider.set(&path, level).map(|()| level));
        }
    }

    let mut levels: Vec<(String, u8, WriteCallback)> = Vec::new();
    while let Ok(first) = queue.recv() {
        for job in std::iter::once(first).chain(queue.try_iter()) {
            match job {
                Job::Set {
                    path,
                    level,
                    complete,
                } => {
                    levels.retain(|(p, _, _)| *p != path);
                    levels.push((path, level, complete));
                }
                Job::Scan => {
                    // The scan has to see the levels set before it.
                    flush(&mut provider, &mut levels);
                    let result = provider.scan();
                    let before = std::mem::replace(&mut *slot.lock(), Scan::Done(result));
                    slot.0.1.notify_all();
                    if matches!(before, Scan::Running { late: true }) {
                        on_late();
                    }
                }
            }
        }
        flush(&mut provider, &mut levels);
    }
}

fn brightness_args(level: u8) -> [(&'static str, VARIANT); 2] {
    [
        // Seconds. CIM passes uint32 as VT_I4.
        ("Timeout", VARIANT::from(1i32)),
        ("Brightness", VARIANT::from(level)),
    ]
}

/// The built-in panels with a controllable backlight, scanned on the calling thread without an
/// overall time limit. For the probe example; the app uses [`panels`].
#[allow(dead_code)]
pub fn scan() -> Result<Found> {
    query().map(|(found, _)| found)
}

/// The panels and the method that sets their level. PCs without a panel report "not supported" or
/// an unknown class, which is an empty result here.
fn query() -> Result<(Found, Option<Method>)> {
    let wmi = Wmi::connect()?;
    let states = match wmi.instances("WmiMonitorBrightness") {
        Ok(states) if !states.is_empty() => states,
        Ok(_) => return Ok(Default::default()),
        Err(e) if is_absent(&e) => return Ok(Default::default()),
        Err(e) => return Err(e),
    };
    let method = wmi.method("WmiMonitorBrightnessMethods", "WmiSetBrightness")?;
    let (mut paths, mut unreadable) = (Vec::new(), Vec::new());
    for object in wmi.instances("WmiMonitorBrightnessMethods")? {
        match text(&object, "InstanceName").and_then(|n| Ok((n, text(&object, "__PATH")?))) {
            Ok(entry) => paths.push(entry),
            Err(e) => unreadable.push(e),
        }
    }
    let mut found = Found::collect(states.iter().filter_map(|s| panel(s, &paths).transpose()));
    found.skipped.append(&mut unreadable);
    Ok((found, Some(method)))
}

/// `None` if the instance has no methods object to set its level with.
fn panel(state: &IWbemClassObject, paths: &[(String, String)]) -> Result<Option<Panel>> {
    let name = text(state, "InstanceName")?;
    let Some((_, path)) = paths.iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)) else {
        return Ok(None);
    };
    let level = u32::try_from(&get(state, "CurrentBrightness")?)?;
    let count = u32::try_from(&get(state, "Levels")?)?;
    let mut steps = bytes(&get(state, "Level")?)?;
    steps.truncate(count as usize);
    Ok(Some(Panel {
        instance: instance_from_wmi(&name),
        level: level.min(100) as u8,
        steps,
        path: path.clone(),
    }))
}

fn is_absent(error: &Error) -> bool {
    [WBEM_E_NOT_SUPPORTED, WBEM_E_INVALID_CLASS, WBEM_E_NOT_FOUND]
        .iter()
        .any(|code| error.code().0 == code.0)
}

/// `DISPLAY\ABC1234\4&1&0&UID8388688_0` without WMI's trailing instance index.
fn instance_from_wmi(name: &str) -> String {
    let instance = match name.rsplit_once('_') {
        Some((head, index)) if !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) => {
            head
        }
        _ => name,
    };
    instance.to_ascii_uppercase()
}

/// The PnP instance inside a monitor device path such as
/// `\\?\DISPLAY#ABC1234#4&1&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}`.
pub fn instance_from_device_path(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let path = path.rsplit_once("#{").map_or(path, |(head, _)| head);
    path.replace('#', "\\").to_ascii_uppercase()
}

fn nearest(steps: &[u8], percent: u8) -> u8 {
    steps
        .iter()
        .copied()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(percent)
}

struct Wmi {
    services: IWbemServices,
}

impl Wmi {
    /// Connects to `root\wmi`, initializing COM for this thread on first use.
    fn connect() -> Result<Self> {
        thread_local! {
            // Never undone: the WMI thread lives as long as the process.
            // A failure (another apartment type) still leaves COM usable.
            // SAFETY: no preconditions.
            static COM: () = { let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }; };
        }
        COM.with(|()| ());
        let none = BSTR::new();
        // SAFETY: COM is initialized on this thread and all arguments outlive the calls.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let services = locator.ConnectServer(
                &BSTR::from(r"root\wmi"),
                &none,
                &none,
                &none,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &none,
                None,
            )?;
            // WMI providers act as the caller, which the default blanket does not allow.
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Self { services })
        }
    }

    fn instances(&self, class: &str) -> Result<Vec<IWbemClassObject>> {
        // SAFETY: plain COM calls on a live connection.
        let rows = unsafe {
            self.services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(format!("SELECT * FROM {class}")),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?
        };
        let mut out = Vec::new();
        loop {
            let (mut row, mut returned) = ([None], 0);
            // SAFETY: `row` and `returned` are valid out-parameters.
            let status = unsafe { rows.Next(QUERY_TIMEOUT_MS, &mut row, &mut returned) };
            check_next(status)?;
            let [Some(object)] = row else { return Ok(out) };
            out.push(object);
        }
    }

    fn method(&self, class: &str, name: &str) -> Result<Method> {
        let (mut definition, mut parameters, mut output) = (None, None, None);
        // SAFETY: valid out-parameters; both signatures are optional.
        unsafe {
            self.services.GetObject(
                &BSTR::from(class),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut definition),
                None,
            )?;
            definition.ok_or_else(Error::empty)?.GetMethod(
                &HSTRING::from(name),
                0,
                &mut parameters,
                &mut output,
            )?;
        }
        let parameters = parameters.ok_or_else(Error::empty)?;
        // Microsoft documents a numeric `ReturnValue`, but a provider can declare the method
        // void; only a declared output is read back after a call, and a failed inspection is
        // reported rather than read as a void method.
        let returns_value = declares_return_value(output.as_ref())?;
        Ok(Method {
            services: self.services.clone(),
            name: BSTR::from(name),
            parameters,
            returns_value,
        })
    }
}

/// `Next` reports a timeout as a success without a row, which would pass for the end of the rows.
fn check_next(status: HRESULT) -> Result<()> {
    if status.0 == WBEM_S_TIMEDOUT.0 {
        return Err(Error::from_hresult(ERROR_TIMEOUT.to_hresult()));
    }
    status.ok()
}

/// A WMI method with input parameters, callable on any instance of its class.
struct Method {
    services: IWbemServices,
    name: BSTR,
    parameters: IWbemClassObject,
    /// Whether the method declares a `ReturnValue` output to check after a call.
    returns_value: bool,
}

impl Method {
    fn input(&self, args: &[(&str, VARIANT)]) -> Result<IWbemClassObject> {
        // SAFETY: plain COM calls; every argument outlives them.
        unsafe {
            let input = self.parameters.SpawnInstance(0)?;
            for (name, value) in args {
                input.Put(&HSTRING::from(*name), 0, value, 0)?;
            }
            Ok(input)
        }
    }

    fn call(&self, path: &BSTR, args: &[(&str, VARIANT)]) -> Result<Option<IWbemClassObject>> {
        let input = self.input(args)?;
        let mut reply = None;
        // SAFETY: plain COM call; every argument outlives it.
        unsafe {
            self.services.ExecMethod(
                path,
                &self.name,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &input,
                Some(&mut reply),
                None,
            )?;
        }
        Ok(reply)
    }
}

/// Whether a `ReturnValue` read declares the output: a found property means a status to check,
/// a missing one means the method is void, and any other failure is reported rather than read
/// as a void method.
fn return_value_declared(read: Result<VARIANT>) -> Result<bool> {
    match read {
        Ok(_) => Ok(true),
        Err(e) if e.code().0 == WBEM_E_NOT_FOUND.0 => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether the method's output signature declares a `ReturnValue` to check after a call.
fn declares_return_value(output: Option<&IWbemClassObject>) -> Result<bool> {
    let Some(output) = output else {
        return Ok(false);
    };
    // SAFETY: plain COM call; the instance outlives the property read.
    let instance = unsafe { output.SpawnInstance(0) }?;
    return_value_declared(get(&instance, "ReturnValue"))
}

fn get(object: &IWbemClassObject, name: &str) -> Result<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: valid out-parameter.
    unsafe { object.Get(&HSTRING::from(name), 0, &mut value, None, None)? };
    Ok(value)
}

fn text(object: &IWbemClassObject, name: &str) -> Result<String> {
    let value = get(object, name)?;
    // SAFETY: the string is only read if the type tag says it is one.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != VT_BSTR {
            return Err(Error::from_hresult(HRESULT(WBEM_E_TYPE_MISMATCH.0)));
        }
        Ok(inner.Anonymous.bstrVal.to_string())
    }
}

/// Copies a `uint8[]` property; any other type is empty.
fn bytes(value: &VARIANT) -> Result<Vec<u8>> {
    // SAFETY: the type tag is checked before the array is read, and the data pointer is only used
    // while the array is locked.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt.0 != VT_ARRAY.0 | VT_UI1.0 || inner.Anonymous.parray.is_null() {
            return Ok(Vec::new());
        }
        let array = inner.Anonymous.parray;
        let count = SafeArrayGetUBound(array, 1)? - SafeArrayGetLBound(array, 1)? + 1;
        let mut data: *mut c_void = null_mut();
        SafeArrayAccessData(array, &mut data)?;
        let out = if count > 0 {
            std::slice::from_raw_parts(data.cast::<u8>(), count as usize).to_vec()
        } else {
            Vec::new()
        };
        SafeArrayUnaccessData(array)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::Foundation::E_FAIL;

    const LONG: Duration = Duration::from_secs(30);

    /// Each scan and each `set` waits for a message from the test, like a driver that hangs.
    struct Gated {
        gate: Receiver<()>,
        log: Sender<(String, u8)>,
    }

    impl Provider for Gated {
        fn scan(&mut self) -> Result<Found> {
            let _ = self.gate.recv();
            Ok(Found::collect([Ok(fake_panel("scanned"))]))
        }

        fn set(&mut self, path: &str, level: u8) -> std::result::Result<(), String> {
            let _ = self.log.send((path.to_owned(), level));
            let _ = self.gate.recv();
            Ok(())
        }
    }

    fn fake_panel(instance: &str) -> Panel {
        Panel {
            instance: instance.to_owned(),
            level: 50,
            steps: Vec::new(),
            path: String::new(),
        }
    }

    fn gated(on_late: fn()) -> (Service, Sender<()>, Receiver<(String, u8)>) {
        let (open, gate) = channel();
        let (log, calls) = channel();
        (
            Service::start(move || Gated { gate, log }, on_late),
            open,
            calls,
        )
    }

    #[test]
    fn a_stuck_scan_is_given_up_and_delivered_late() {
        static LATE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
        let (service, open, _calls) = gated(|| {
            *LATE.0.lock().unwrap() = true;
            LATE.1.notify_all();
        });
        assert!(service.scan(Duration::ZERO).is_none());
        // Would sit out the whole wait if it waited for the stuck scan again.
        assert!(service.scan(Duration::MAX).is_none());

        open.send(()).unwrap();
        let late = LATE.0.lock().unwrap();
        let (late, _) = LATE.1.wait_timeout_while(late, LONG, |l| !*l).unwrap();
        assert!(*late, "the caller is told about the late result");
        let found = service.scan(Duration::ZERO).unwrap().unwrap();
        assert_eq!(found.panels[0].instance, "scanned");
    }

    #[test]
    fn a_scan_in_time_is_not_reported_as_late() {
        static LATE: AtomicUsize = AtomicUsize::new(0);
        let (service, open, _calls) = gated(|| {
            LATE.fetch_add(1, Ordering::SeqCst);
        });
        for _ in 0..2 {
            open.send(()).unwrap();
            assert!(service.scan(LONG).unwrap().is_ok());
        }
        assert_eq!(LATE.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_stuck_set_does_not_block_and_later_levels_collapse() {
        let (service, open, calls) = gated(|| {});
        service.set("a", 1, Box::new(|_| {})).unwrap();
        assert_eq!(calls.recv_timeout(LONG).unwrap(), ("a".to_owned(), 1));
        // The provider now hangs in that call.
        for level in 2..=9 {
            service.set("a", level, Box::new(|_| {})).unwrap();
        }
        service.set("b", 5, Box::new(|_| {})).unwrap();
        for _ in 0..3 {
            open.send(()).unwrap();
        }
        assert_eq!(calls.recv_timeout(LONG).unwrap(), ("a".to_owned(), 9));
        assert_eq!(calls.recv_timeout(LONG).unwrap(), ("b".to_owned(), 5));
    }

    #[test]
    fn write_completion_reports_failures_and_snapped_level() {
        struct Fake;
        impl Provider for Fake {
            fn scan(&mut self) -> Result<Found> {
                Ok(Found::default())
            }
            fn set(&mut self, path: &str, _: u8) -> std::result::Result<(), String> {
                if path == "bad" {
                    Err("write failed".into())
                } else {
                    Ok(())
                }
            }
        }
        let service = Service::start(|| Fake, || {});
        let (sender, receiver) = channel();
        let first = sender.clone();
        service
            .set(
                "good",
                nearest(&[20, 40, 60], 37),
                Box::new(move |r| {
                    first.send(r).unwrap();
                }),
            )
            .unwrap();
        service
            .set(
                "bad",
                40,
                Box::new(move |r| {
                    sender.send(r).unwrap();
                }),
            )
            .unwrap();
        assert_eq!(receiver.recv_timeout(LONG).unwrap(), Ok(40));
        assert_eq!(
            receiver.recv_timeout(LONG).unwrap(),
            Err("write failed".into())
        );
    }

    #[test]
    fn a_void_method_write_succeeds_without_a_return_value() {
        // The installed provider can declare WmiSetBrightness void despite the documented
        // signature; a call without a COM error then succeeded.
        assert_eq!(write_outcome(false, None), Ok(()));
        assert_eq!(write_outcome(true, Some(Ok(0))), Ok(()));
        assert_eq!(
            write_outcome(true, Some(Ok(5))),
            Err("WMI brightness status 5".to_owned())
        );
        assert_eq!(
            write_outcome(true, None),
            Err("WMI brightness method returned no result".to_owned())
        );
        assert_eq!(
            write_outcome(true, Some(Err("WMI result unavailable".to_owned()))),
            Err("WMI result unavailable".to_owned())
        );
    }

    #[test]
    fn output_detection_distinguishes_an_absent_return_value_from_a_failure() {
        // A found ReturnValue property means a status to check...
        assert!(return_value_declared(Ok(VARIANT::default())).unwrap());
        // ...a missing one means the method is void...
        assert!(
            !return_value_declared(Err(Error::from_hresult(HRESULT(WBEM_E_NOT_FOUND.0)))).unwrap()
        );
        // ...and any other inspection failure must not be read as a void method.
        assert!(
            return_value_declared(Err(Error::from_hresult(HRESULT(WBEM_E_PROVIDER_FAILURE.0))))
                .is_err()
        );
        assert!(return_value_declared(Err(Error::from_hresult(E_FAIL))).is_err());
    }

    #[test]
    fn a_query_timeout_is_an_error() {
        assert!(check_next(HRESULT(WBEM_S_TIMEDOUT.0)).is_err());
        assert!(check_next(HRESULT(WBEM_S_FALSE.0)).is_ok(), "end of rows");
        assert!(check_next(HRESULT(0)).is_ok());
        assert!(check_next(HRESULT(WBEM_E_PROVIDER_FAILURE.0)).is_err());
    }

    #[test]
    fn an_unreadable_instance_keeps_the_other_panels() {
        let bad = || Error::from_hresult(HRESULT(WBEM_E_TYPE_MISMATCH.0));
        let found = Found::collect([Err(bad()), Ok(fake_panel("good"))]);
        assert_eq!(found.panels.len(), 1);
        assert_eq!(found.panels[0].instance, "good");
        assert_eq!(found.skipped.len(), 1);
    }

    #[test]
    fn wmi_and_display_config_names_match() {
        let path =
            r"\\?\DISPLAY#ABC1234#4&1a2b&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        let instance = instance_from_device_path(path);
        assert_eq!(instance, r"DISPLAY\ABC1234\4&1A2B&0&UID8388688");
        assert_eq!(
            instance_from_wmi(r"DISPLAY\ABC1234\4&1a2b&0&UID8388688_0"),
            instance
        );
        assert_ne!(
            instance_from_wmi(r"DISPLAY\ABC1234\4&1a2b&0&UID8388689_0"),
            instance
        );
    }

    #[test]
    fn only_a_numeric_suffix_is_dropped() {
        assert_eq!(instance_from_wmi(r"DISPLAY\A_B\1_12"), r"DISPLAY\A_B\1");
        assert_eq!(instance_from_wmi(r"DISPLAY\A_B"), r"DISPLAY\A_B");
    }

    #[test]
    fn levels_snap_to_supported_steps() {
        assert_eq!(nearest(&[0, 10, 40, 100], 30), 40);
        assert_eq!(nearest(&[0, 10, 40, 100], 100), 100);
        assert_eq!(nearest(&[5, 50], 0), 5);
        assert_eq!(nearest(&[], 37), 37);
    }

    /// Windows registers the class on desktops too, so its signature can be checked without a panel.
    #[test]
    #[ignore = "needs the WMI service"]
    fn brightness_arguments_fit_the_signature() {
        let wmi = Wmi::connect().unwrap();
        let method = wmi
            .method("WmiMonitorBrightnessMethods", "WmiSetBrightness")
            .unwrap();
        let input = method.input(&brightness_args(42)).unwrap();
        assert_eq!(
            u32::try_from(&get(&input, "Brightness").unwrap()).unwrap(),
            42
        );
        assert_eq!(u32::try_from(&get(&input, "Timeout").unwrap()).unwrap(), 1);
        // The stored detection must match the production check on an independently fetched
        // output signature; the classification itself is unit-tested without COM.
        let (mut definition, mut output) = (None, None);
        // SAFETY: valid out-parameters.
        unsafe {
            wmi.services
                .GetObject(
                    &BSTR::from("WmiMonitorBrightnessMethods"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    Some(&mut definition),
                    None,
                )
                .unwrap();
            definition
                .unwrap()
                .GetMethod(
                    &HSTRING::from("WmiSetBrightness"),
                    0,
                    null_mut(),
                    &mut output,
                )
                .unwrap();
        }
        assert_eq!(
            method.returns_value,
            declares_return_value(output.as_ref()).unwrap()
        );
    }

    /// Exercises the same query, method-call and array code as a laptop panel, but only reads the
    /// EDID, so it also works on desktops: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a connected monitor"]
    fn reads_edid_through_a_wmi_method() {
        let wmi = Wmi::connect().unwrap();
        let class = "WmiMonitorDescriptorMethods";
        let method = wmi.method(class, "WmiGetMonitorRawEEdidV1Block").unwrap();
        let monitor = wmi.instances(class).unwrap().remove(0);
        let path = BSTR::from(text(&monitor, "__PATH").unwrap());
        let reply = method
            .call(&path, &[("BlockId", VARIANT::from(0u8))])
            .unwrap()
            .unwrap();
        let edid = bytes(&get(&reply, "BlockContent").unwrap()).unwrap();
        assert_eq!(edid.len(), 128);
        assert_eq!(edid[..8], [0, 255, 255, 255, 255, 255, 255, 0]);
    }
}
