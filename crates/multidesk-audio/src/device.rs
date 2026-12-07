//! Descoberta e seleção de dispositivos via `cpal`.

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, SupportedStreamConfig};
use multidesk_core::config::{virtual_cable, DeviceSelector};

use crate::AudioError;

/// Descrição de um dispositivo para listagem.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub is_input: bool,
    pub is_output: bool,
    pub is_default: bool,
    /// Ex.: "48000 Hz, 2 canais, F32".
    pub format: String,
}

/// Lista dispositivos de entrada e saída do host padrão.
pub fn list_devices() -> Result<Vec<DeviceInfo>, AudioError> {
    let host = cpal::default_host();
    let default_in = host.default_input_device().and_then(|d| d.name().ok());
    let default_out = host.default_output_device().and_then(|d| d.name().ok());
    let mut out = Vec::new();

    for d in host.input_devices().map_err(backend)? {
        let name = d.name().unwrap_or_else(|_| "<sem nome>".into());
        let format = d.default_input_config().map(|c| describe(&c)).unwrap_or_default();
        out.push(DeviceInfo {
            is_default: default_in.as_deref() == Some(name.as_str()),
            name,
            is_input: true,
            is_output: false,
            format,
        });
    }
    for d in host.output_devices().map_err(backend)? {
        let name = d.name().unwrap_or_else(|_| "<sem nome>".into());
        let format = d.default_output_config().map(|c| describe(&c)).unwrap_or_default();
        out.push(DeviceInfo {
            is_default: default_out.as_deref() == Some(name.as_str()),
            name,
            is_input: false,
            is_output: true,
            format,
        });
    }
    Ok(out)
}

fn describe(c: &SupportedStreamConfig) -> String {
    format!("{} Hz, {} canais, {:?}", c.sample_rate().0, c.channels(), c.sample_format())
}

pub(crate) fn backend<E: std::fmt::Display>(e: E) -> AudioError {
    AudioError::Backend(e.to_string())
}

/// Dispositivo resolvido com o formato que será usado.
pub(crate) struct Resolved {
    pub device: Device,
    pub config: SupportedStreamConfig,
    pub label: String,
}

fn find_by_name(devices: impl Iterator<Item = Device>, needle: &str) -> Option<Device> {
    let needle = needle.to_lowercase();
    devices.into_iter().find(|d| d.name().map(|n| n.to_lowercase().contains(&needle)).unwrap_or(false))
}

/// Resolve o dispositivo de captura (`None`: captura desativada).
pub(crate) fn resolve_capture(sel: &DeviceSelector) -> Result<Option<Resolved>, AudioError> {
    let host = cpal::default_host();
    let (device, loopback) = match sel {
        DeviceSelector::None => return Ok(None),
        DeviceSelector::Default | DeviceSelector::Auto => (
            host.default_input_device().ok_or_else(|| AudioError::DeviceNotFound("entrada padrão".into()))?,
            false,
        ),
        DeviceSelector::Named(name) => (
            find_by_name(host.input_devices().map_err(backend)?, name)
                .ok_or_else(|| AudioError::DeviceNotFound(name.clone()))?,
            false,
        ),
        DeviceSelector::Loopback(name) => {
            if !cfg!(target_os = "windows") {
                return Err(AudioError::Unsupported(
                    "loopback nativo só existe no Windows; no Linux use o nome da fonte \
                     \"Monitor of ...\" do PulseAudio/PipeWire"
                        .into(),
                ));
            }
            let device = match name {
                None => host
                    .default_output_device()
                    .ok_or_else(|| AudioError::DeviceNotFound("saída padrão".into()))?,
                Some(n) => find_by_name(host.output_devices().map_err(backend)?, n)
                    .ok_or_else(|| AudioError::DeviceNotFound(n.clone()))?,
            };
            (device, true)
        }
    };

    // No WASAPI, abrir um stream de entrada sobre um dispositivo de saída
    // ativa a captura em modo loopback; o formato é o da saída.
    let config = if loopback {
        device.default_output_config().map_err(backend)?
    } else {
        device.default_input_config().map_err(backend)?
    };
    let label = device.name().unwrap_or_default();
    Ok(Some(Resolved { device, config, label }))
}

/// Resolve o dispositivo de reprodução (`None`: reprodução desativada).
pub(crate) fn resolve_playback(sel: &DeviceSelector) -> Result<Option<Resolved>, AudioError> {
    let host = cpal::default_host();
    let device = match sel {
        DeviceSelector::None => return Ok(None),
        DeviceSelector::Auto => {
            let outputs: Vec<Device> = host.output_devices().map_err(backend)?.collect();
            let names: Vec<String> = outputs.iter().map(|d| d.name().unwrap_or_default()).collect();
            let Some(chosen) = virtual_cable(names.iter().map(String::as_str)) else {
                tracing::warn!(
                    "nenhum cabo de áudio virtual encontrado; o áudio recebido não será reproduzido (instale o VB-Audio Virtual Cable ou escolha um dispositivo)"
                );
                return Ok(None);
            };
            let i = names.iter().position(|n| n == chosen).unwrap_or_default();
            outputs.into_iter().nth(i).ok_or_else(|| AudioError::DeviceNotFound(chosen.to_string()))?
        }
        DeviceSelector::Default => {
            host.default_output_device().ok_or_else(|| AudioError::DeviceNotFound("saída padrão".into()))?
        }
        DeviceSelector::Named(name) => find_by_name(host.output_devices().map_err(backend)?, name)
            .ok_or_else(|| AudioError::DeviceNotFound(name.clone()))?,
        DeviceSelector::Loopback(_) => {
            return Err(AudioError::Unsupported("loopback não se aplica à reprodução".into()))
        }
    };
    let config = device.default_output_config().map_err(backend)?;
    let label = device.name().unwrap_or_default();
    Ok(Some(Resolved { device, config, label }))
}
