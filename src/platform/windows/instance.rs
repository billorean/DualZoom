use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

use super::WinError;

/// Nombre del Mutex de sesión usado tanto por DualZoom como por Inno Setup (`AppMutex`).
pub const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\DualZoom_SingleInstance";

/// Resultado al intentar adquirir el bloqueo de instancia única.
pub enum InstanceAcquire {
    Acquired(SingleInstance),
    AlreadyRunning,
}

/// Bloqueo RAII de instancia única basado en un Mutex nombrado de Windows.
pub struct SingleInstance {
    handle: HANDLE,
}

impl SingleInstance {
    pub fn acquire_default() -> Result<InstanceAcquire, WinError> {
        Self::acquire_named(SINGLE_INSTANCE_MUTEX_NAME)
    }

    pub fn acquire_named(name: &str) -> Result<InstanceAcquire, WinError> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();

        // SAFETY: `wide` es una cadena UTF-16 terminada en nulo válida; atributos nulos indican
        // seguridad por defecto de la sesión actual del usuario.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            return Err(WinError::last("CreateMutexW"));
        }

        // SAFETY: `GetLastError` consulta inmediatamente el estado de la llamada previa.
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            // SAFETY: Cerramos el handle duplicado ya que otra instancia posee el mutex.
            unsafe {
                CloseHandle(handle);
            }
            return Ok(InstanceAcquire::AlreadyRunning);
        }

        Ok(InstanceAcquire::Acquired(Self { handle }))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` fue creado por `CreateMutexW` y solo se cierra una vez aquí.
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_mutex_prevents_second_instance_and_releases_on_drop() {
        let test_name = format!("Local\\DualZoom_UnitTest_{}", std::process::id());
        let first = match SingleInstance::acquire_named(&test_name).unwrap() {
            InstanceAcquire::Acquired(guard) => guard,
            InstanceAcquire::AlreadyRunning => panic!("primera adquisición debe tener éxito"),
        };

        assert!(matches!(
            SingleInstance::acquire_named(&test_name).unwrap(),
            InstanceAcquire::AlreadyRunning
        ));

        drop(first);

        assert!(matches!(
            SingleInstance::acquire_named(&test_name).unwrap(),
            InstanceAcquire::Acquired(_)
        ));
    }
}
