//! Lo mínimo del sonido de Windows: las líneas del mezclador de un proceso, tomar lo que
//! suena de él y reproducir. Todo pasa por la memoria; nada se guarda.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{IUnknown, Interface, Result, Vtable, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub const RATE: u32 = 48_000;
/// Un instante de sonido: izquierda y derecha.
pub type Frame = [f32; 2];

/// Una vez al empezar cada hilo que use este módulo.
pub fn init() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn format(rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3, // coma flotante
        nChannels: 2,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

fn devices() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Identificador de la salida predeterminada, para notar cuándo cambia.
pub fn default_device() -> Option<String> {
    unsafe {
        let id = devices().ok()?.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?.GetId().ok()?;
        let name = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const c_void));
        name
    }
}

/// Una línea del mezclador de Windows.
#[derive(Clone)]
pub struct Session {
    meter: IAudioMeterInformation,
    volume: ISimpleAudioVolume,
    control: IAudioSessionControl2,
}

impl Session {
    /// Las líneas de un proceso, en cualquier salida.
    pub fn of(pid: u32) -> Vec<Session> {
        unsafe { Self::scan(pid) }.unwrap_or_default()
    }

    unsafe fn scan(pid: u32) -> Result<Vec<Session>> {
        let mut found = Vec::new();
        let list = devices()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..list.GetCount()? {
            let Ok(manager) = list.Item(d)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            for i in 0..sessions.GetCount()? {
                let Ok(control) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                if control.GetProcessId().ok() == Some(pid) {
                    found.push(Session { meter: control.cast()?, volume: control.cast()?, control });
                }
            }
        }
        Ok(found)
    }

    pub fn alive(&self) -> bool {
        unsafe { self.control.GetState() }.is_ok_and(|s| s != AudioSessionStateExpired)
    }

    /// Pico de cada canal en este momento, de 0 a 1.
    pub fn peaks(&self) -> Frame {
        unsafe {
            let n = self.meter.GetMeteringChannelCount().unwrap_or(0) as usize;
            let mut p = [0.0; 16];
            if n == 0 || n > p.len() || self.meter.GetChannelsPeakValues(&mut p[..n]).is_err() {
                return [0.0; 2];
            }
            [p[0], p[n.min(2) - 1]]
        }
    }

    pub fn volume(&self) -> f32 {
        unsafe { self.volume.GetMasterVolume() }.unwrap_or(1.0)
    }

    pub fn set_volume(&self, v: f32) {
        let _ = unsafe { self.volume.SetMasterVolume(v, std::ptr::null()) };
    }
}

struct Signal(HANDLE);

impl Signal {
    fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateEventW(None, false, false, PCWSTR::null()) }?))
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Lo que suena de un proceso y de sus hijos. Requiere Windows 10 2004 o posterior.
pub struct Capture {
    client: IAudioClient,
    reader: IAudioCaptureClient,
    signal: Signal,
}

impl Capture {
    pub fn new(pid: u32) -> Result<Self> {
        unsafe {
            let client = loopback(pid)?;
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &format(RATE), None)?;
            let signal = Signal::new()?;
            client.SetEventHandle(signal.0)?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self { client, reader, signal })
        }
    }

    /// Espera a que llegue sonido, como mucho `ms`.
    pub fn wait(&self, ms: u32) {
        unsafe { WaitForSingleObject(self.signal.0, ms) };
    }

    /// Añade a `out` todo lo que haya llegado.
    pub fn read(&self, out: &mut Vec<Frame>) -> Result<()> {
        unsafe {
            while self.reader.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    out.resize(out.len() + frames as usize, [0.0; 2]);
                } else {
                    out.extend_from_slice(std::slice::from_raw_parts(data as *const Frame, frames as usize));
                }
                self.reader.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Reproduce en la salida predeterminada.
pub struct Output {
    client: IAudioClient,
    writer: IAudioRenderClient,
    size: u32,
}

impl Output {
    pub fn new() -> Result<Self> {
        Self::at(RATE)
    }

    /// Con otra frecuencia; Windows la convierte a la de la salida.
    pub fn at(rate: u32) -> Result<Self> {
        unsafe {
            let client: IAudioClient = devices()?.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format(rate), None)?;
            let (writer, size) = (client.GetService()?, client.GetBufferSize()?);
            client.Start()?;
            Ok(Self { client, writer, size })
        }
    }

    /// Lo que aún no ha sonado.
    pub fn pending(&self) -> Result<u32> {
        unsafe { self.client.GetCurrentPadding() }
    }

    /// Escribe lo que quepa.
    pub fn write(&self, frames: &[Frame]) -> Result<()> {
        unsafe {
            let n = (frames.len() as u32).min(self.size - self.pending()?);
            if n > 0 {
                let to = self.writer.GetBuffer(n)?;
                std::ptr::copy_nonoverlapping(frames.as_ptr(), to as *mut Frame, n as usize);
                self.writer.ReleaseBuffer(n, 0)?;
            }
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

// ── Activar la captura de un proceso ──
//
// Windows avisa de que está lista llamando a un objeto COM nuestro. Es tan pequeño que se
// escribe a mano: primero el puntero a su tabla de funciones y, detrás, la marca de «listo».

#[repr(C)]
struct Handler {
    table: &'static HandlerTable,
    done: AtomicBool,
}

#[repr(C)]
struct HandlerTable {
    query: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> HRESULT,
    add: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    completed: unsafe extern "system" fn(*mut Handler, *mut c_void) -> HRESULT,
}

static HANDLER: HandlerTable = HandlerTable { query, add: count, release: count, completed };
/// IAgileObject: se nos puede llamar desde cualquier hilo.
const AGILE: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);

unsafe extern "system" fn query(this: *mut Handler, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    let known = [IUnknown::IID, IActivateAudioInterfaceCompletionHandler::IID, AGILE].contains(&*id);
    *out = if known { this as *mut c_void } else { std::ptr::null_mut() };
    HRESULT(if known { 0 } else { 0x8000_4002_u32 as i32 })
}

/// No lleva la cuenta: el objeto no se libera nunca (ver `loopback`).
unsafe extern "system" fn count(_: *mut Handler) -> u32 {
    1
}

unsafe extern "system" fn completed(this: *mut Handler, _: *mut c_void) -> HRESULT {
    (*this).done.store(true, Ordering::Release);
    HRESULT(0)
}

/// PROPVARIANT con un BLOB dentro.
#[repr(C)]
struct Blob {
    kind: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const c_void,
}

unsafe fn loopback(pid: u32) -> Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = Blob {
        kind: 65, // VT_BLOB
        reserved: [0; 3],
        size: std::mem::size_of_val(&params) as u32,
        data: &params as *const _ as *const c_void,
    };
    // 16 bytes que se quedan para siempre: así Windows puede llamar tarde sin peligro.
    let raw: *mut Handler = Box::into_raw(Box::new(Handler { table: &HANDLER, done: AtomicBool::new(false) }));
    let handler = IActivateAudioInterfaceCompletionHandler::from_raw(raw as *mut c_void);
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&blob as *const Blob as *const _),
        &handler,
    )?;
    let start = Instant::now();
    while !(*raw).done.load(Ordering::Acquire) {
        if start.elapsed() > Duration::from_secs(3) {
            return Err(E_FAIL.into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let (mut status, mut client) = (HRESULT(0), None);
    op.GetActivateResult(&mut status, &mut client)?;
    status.ok()?;
    client.ok_or(windows::core::Error::from(E_FAIL))?.cast()
}
