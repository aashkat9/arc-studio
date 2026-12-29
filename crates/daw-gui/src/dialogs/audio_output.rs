use std::fmt;

use daw_core::{InputDevice, OutputDevice, audio_devices, audio_hosts, audio_input_devices};
use daw_model::{AudioOutputSettings, RuntimeAction};
use iced::widget::{Space, button, column, row, scrollable};
use iced::{Alignment, Border, Element, Length};

use crate::app::{App, Message};
use crate::prefs;
use crate::theme;
use crate::widgets::dropdown::dropdown;

use super::{Dialog, DialogMessage, parts};

const BUFFER_SIZES: [u32; 5] = [64, 128, 256, 512, 1024];
const COMMON_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
const LIST_HEIGHT: f32 = 180.0;
const NO_INPUT: &str = "No input";

#[derive(Debug, Clone)]
pub enum DeviceList {
    Loading,
    Ready(Vec<OutputDevice>),
    Failed(String),
}

/// What the Audio output card holds while it is open.
#[derive(Debug, Clone)]
pub struct AudioForm {
    pub host: Option<String>,
    pub hosts: Vec<String>,
    pub devices: DeviceList,
    /// The chosen device's name, `None` for the host's default.
    pub device: Option<String>,
    /// The names of the input devices of the host.
    pub inputs: Vec<String>,
    /// The chosen input device, `None` for no input.
    pub input_device: Option<String>,
    pub buffer_frames: u32,
    /// Shown above the fields when the card opened because the device went away.
    pub banner: Option<String>,
    pub error: Option<String>,
    /// The rate the buffer's milliseconds are worked out at.
    pub rate: u32,
}

/// A buffer size as the dropdown shows it: "128 frames · 2.7 ms".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferChoice {
    pub frames: u32,
    rate: u32,
}

impl fmt::Display for BufferChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} frames · {}",
            self.frames,
            buffer_milliseconds(self.frames, self.rate)
        )
    }
}

pub fn buffer_milliseconds(frames: u32, rate: u32) -> String {
    let milliseconds = f64::from(frames) * 1000.0 / f64::from(rate.max(1));
    format!("{milliseconds:.1} ms")
}

/// The usual rates a device can run at, as "44.1, 48 kHz". "—" when it offers none of them.
pub fn rates_label(ranges: &[(u32, u32)]) -> String {
    let rates: Vec<String> = COMMON_RATES
        .iter()
        .filter(|rate| ranges.iter().any(|(low, high)| (low..=high).contains(rate)))
        .map(|rate| (f64::from(*rate) / 1000.0).to_string())
        .collect();
    if rates.is_empty() {
        return "—".to_owned();
    }
    format!("{} kHz", rates.join(", "))
}

fn buffer_choices(current: u32, rate: u32) -> Vec<BufferChoice> {
    let mut sizes = BUFFER_SIZES.to_vec();
    if !sizes.contains(&current) {
        sizes.push(current);
        sizes.sort_unstable();
    }
    sizes
        .into_iter()
        .map(|frames| BufferChoice { frames, rate })
        .collect()
}

pub fn view(form: &AudioForm) -> Element<'_, Message> {
    let mut content = column![theme::title("Audio output")].spacing(8);
    if let Some(banner) = &form.banner {
        content = content.push(parts::notice_row(theme::RECORD, banner.as_str(), true));
    }
    content = content
        .push(
            column![
                parts::field_label("Host"),
                parts::field(
                    dropdown(form.hosts.clone(), form.host.clone(), |host| {
                        Message::Dialog(DialogMessage::HostChanged(host))
                    })
                    .placeholder("System default")
                    .text_size(theme::BODY_SIZE)
                    .width(Length::Fill)
                ),
            ]
            .spacing(6),
        )
        .push(column![parts::field_label("Output device"), device_list(form),].spacing(6))
        .push(column![parts::field_label("Input device"), input_picker(form)].spacing(6))
        .push(
            column![
                parts::field_label("Buffer"),
                parts::field(
                    dropdown(
                        buffer_choices(form.buffer_frames, form.rate),
                        Some(BufferChoice {
                            frames: form.buffer_frames,
                            rate: form.rate,
                        }),
                        |choice| Message::Dialog(DialogMessage::BufferChanged(choice.frames)),
                    )
                    .text_size(theme::BODY_SIZE)
                    .width(Length::Fill)
                ),
            ]
            .spacing(6)
            .width(248),
        );
    if let Some(error) = &form.error {
        content = content.push(parts::notice_row(theme::RECORD, error.as_str(), false));
    }
    let actions = row![
        Space::new().width(Length::Fill),
        parts::quiet_button("Cancel", Some(Message::Dialog(DialogMessage::CloseAudio))),
        parts::primary_button(
            "Use device",
            can_use(form).then_some(Message::Dialog(DialogMessage::UseDevice)),
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    content.push(Space::new().height(8)).push(actions).into()
}

fn input_picker(form: &AudioForm) -> Element<'_, Message> {
    let mut options = vec![NO_INPUT.to_owned()];
    options.extend(form.inputs.iter().cloned());
    let selected = form
        .input_device
        .clone()
        .unwrap_or_else(|| NO_INPUT.to_owned());
    parts::field(
        dropdown(options, Some(selected), |name| {
            let device = (name != NO_INPUT).then_some(name);
            Message::Dialog(DialogMessage::InputPicked(device))
        })
        .text_size(theme::BODY_SIZE)
        .width(Length::Fill),
    )
}

/// A device that is no longer listed cannot be played through.
fn can_use(form: &AudioForm) -> bool {
    let DeviceList::Ready(devices) = &form.devices else {
        return false;
    };
    match &form.device {
        Some(name) => devices.iter().any(|device| &device.name == name),
        None => true,
    }
}

fn device_list(form: &AudioForm) -> Element<'_, Message> {
    let devices = match &form.devices {
        DeviceList::Loading => return list_message("Looking for devices…"),
        DeviceList::Failed(error) => return list_message(error.as_str()),
        DeviceList::Ready(devices) => devices,
    };
    let mut rows = column![].spacing(4);
    rows = rows.push(system_default_row(form, devices));
    for device in devices {
        let selected = form.device.as_deref() == Some(device.name.as_str());
        rows = rows.push(device_row(
            &device.name,
            device.is_default.then_some("Default"),
            &format!("{} ch", device.channels),
            &rates_label(&device.rates),
            selected,
            Some(Message::Dialog(DialogMessage::DevicePicked(
                device.name.clone(),
            ))),
        ));
    }
    if let Some(name) = form
        .device
        .as_ref()
        .filter(|name| !devices.iter().any(|device| &device.name == *name))
    {
        rows = rows.push(device_row(
            &format!("{name}  (not connected)"),
            None,
            "—",
            "—",
            true,
            None,
        ));
    }
    scrollable(rows).height(LIST_HEIGHT).into()
}

/// The first row: follow whatever the host's default device is. It names that device, so the
/// choice is not blind.
fn system_default_row<'a>(form: &AudioForm, devices: &[OutputDevice]) -> Element<'a, Message> {
    let default = devices.iter().find(|device| device.is_default);
    let (name, channels, rates) = match default {
        Some(device) => (
            format!("System default · {}", device.name),
            format!("{} ch", device.channels),
            rates_label(&device.rates),
        ),
        None => ("System default".to_owned(), "—".to_owned(), "—".to_owned()),
    };
    device_row(
        &name,
        None,
        &channels,
        &rates,
        form.device.is_none(),
        Some(Message::Dialog(DialogMessage::DefaultPicked)),
    )
}

fn list_message(message: &str) -> Element<'_, Message> {
    parts::field(theme::body(message).color(theme::TEXT_MUTED))
}

fn device_row<'a>(
    name: &str,
    tag: Option<&str>,
    channels: &str,
    rates: &str,
    selected: bool,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let text_color = if on_press.is_some() {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    let mut name_cell = row![theme::body(name.to_owned()).color(text_color)]
        .spacing(8)
        .align_y(Alignment::Center);
    if let Some(tag) = tag {
        name_cell = name_cell.push(theme::body(tag.to_owned()).color(theme::TEXT_MUTED));
    }
    let content = row![
        name_cell.width(Length::Fill),
        theme::body(channels.to_owned())
            .color(theme::TEXT_MUTED)
            .width(60),
        theme::body(rates.to_owned())
            .color(theme::TEXT_MUTED)
            .width(130),
    ]
    .align_y(Alignment::Center);
    button(iced::widget::container(content).center_y(Length::Fill))
        .padding([0, 12])
        .width(Length::Fill)
        .height(parts::FIELD_HEIGHT)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered) && !selected;
            let fill = if selected || hovered {
                theme::RAISED
            } else {
                theme::CANVAS
            };
            button::Style {
                background: Some(fill.into()),
                text_color: theme::TEXT,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .on_press_maybe(on_press)
        .into()
}

impl App {
    /// Opens the card and starts listing the devices of the saved host. `banner` says why the
    /// card opened on its own.
    pub(crate) fn show_audio_output(&mut self, banner: Option<String>) -> iced::Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return iced::Task::none();
        };
        let rate = self
            .telemetry
            .as_ref()
            .map(|telemetry| telemetry.health.output_rate_hz)
            .filter(|rate| *rate > 0)
            .unwrap_or(session.state().project_sample_rate);
        let settings = self.audio_settings.clone();
        self.dialog = Some(Dialog::AudioOutput(AudioForm {
            host: settings.host.clone(),
            hosts: audio_hosts(),
            devices: DeviceList::Loading,
            device: settings.device,
            inputs: Vec::new(),
            input_device: settings.input_device,
            buffer_frames: settings.buffer_frames,
            banner,
            error: None,
            rate,
        }));
        load_devices(settings.host)
    }

    pub(crate) fn audio_host_changed(&mut self, host: String) -> iced::Task<Message> {
        let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() else {
            return iced::Task::none();
        };
        form.host = Some(host.clone());
        form.device = None;
        form.input_device = None;
        form.inputs = Vec::new();
        form.devices = DeviceList::Loading;
        load_devices(Some(host))
    }

    pub(crate) fn audio_devices_loaded(
        &mut self,
        host: Option<&str>,
        result: Result<Vec<OutputDevice>, String>,
    ) {
        let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() else {
            return;
        };
        // A slow answer for a host the user has since left must not replace the newer list.
        if form.host.as_deref() != host {
            return;
        }
        form.devices = match result {
            Ok(devices) => DeviceList::Ready(devices),
            Err(error) => DeviceList::Failed(error),
        };
    }

    pub(crate) fn audio_input_devices_loaded(
        &mut self,
        host: Option<&str>,
        result: Result<Vec<InputDevice>, String>,
    ) {
        let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() else {
            return;
        };
        if form.host.as_deref() != host {
            return;
        }
        match result {
            Ok(devices) => form.inputs = devices.into_iter().map(|device| device.name).collect(),
            Err(error) => form.error = Some(format!("Could not list the inputs: {error}")),
        }
    }

    pub(crate) fn audio_input_picked(&mut self, name: Option<String>) {
        if let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() {
            form.input_device = name;
            form.error = None;
        }
    }

    pub(crate) fn audio_device_picked(&mut self, name: String) {
        if let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() {
            form.device = Some(name);
            form.error = None;
        }
    }

    pub(crate) fn audio_default_picked(&mut self) {
        if let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() {
            form.device = None;
            form.error = None;
        }
    }

    pub(crate) fn audio_buffer_changed(&mut self, frames: u32) {
        if let Some(Dialog::AudioOutput(form)) = self.dialog.as_mut() {
            form.buffer_frames = frames;
        }
    }

    pub(crate) fn use_audio_device(&mut self) {
        let (Some(Dialog::AudioOutput(form)), Some(session)) =
            (self.dialog.as_mut(), self.session.as_mut())
        else {
            return;
        };
        if !can_use(form) {
            return;
        }
        let settings = AudioOutputSettings {
            host: form.host.clone(),
            device: form.device.clone(),
            input_device: form.input_device.clone(),
            buffer_frames: form.buffer_frames,
        };
        if let Err(error) = session.run(&RuntimeAction::StartAudio(settings.clone())) {
            form.error = Some(format!("Could not use this device: {error}"));
            return;
        }
        let saved = prefs::save_audio_settings(&settings);
        self.audio_settings = settings;
        self.dialog = None;
        if let Err(error) = saved {
            self.add_status(format!("Could not remember the audio output: {error}"));
        }
    }

    pub(crate) fn close_audio_output(&mut self) {
        if matches!(self.dialog, Some(Dialog::AudioOutput(_))) {
            self.dialog = None;
        }
    }

    /// The card opens by itself when the device in use disappears, unless another card is up.
    pub(crate) fn device_lost(&mut self) -> iced::Task<Message> {
        if self.dialog.is_some() {
            self.add_status("The audio device was lost");
            return iced::Task::none();
        }
        let name = self
            .audio_settings
            .device
            .clone()
            .unwrap_or_else(|| "The audio device".to_owned());
        self.show_audio_output(Some(format!("{name} was disconnected. Playback stopped.")))
    }
}

fn load_devices(host: Option<String>) -> iced::Task<Message> {
    iced::Task::batch([load_outputs(host.clone()), load_inputs(host)])
}

fn load_inputs(host: Option<String>) -> iced::Task<Message> {
    let listed_host = host.clone();
    iced::Task::perform(
        super::on_thread(move || {
            audio_input_devices(host.as_deref()).map_err(|error| error.to_string())
        }),
        move |result| {
            let result = result.unwrap_or_else(|| Err("Listing inputs stopped".to_owned()));
            Message::Dialog(DialogMessage::InputDevicesLoaded(
                listed_host.clone(),
                result,
            ))
        },
    )
}

fn load_outputs(host: Option<String>) -> iced::Task<Message> {
    let listed_host = host.clone();
    iced::Task::perform(
        super::on_thread(move || audio_devices(host.as_deref()).map_err(|error| error.to_string())),
        move |result| {
            let result = result.unwrap_or_else(|| Err("Listing devices stopped".to_owned()));
            Message::Dialog(DialogMessage::DevicesLoaded(listed_host.clone(), result))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_listed_in_kilohertz() {
        assert_eq!(rates_label(&[(44_100, 48_000)]), "44.1, 48 kHz");
        assert_eq!(rates_label(&[(8_000, 22_050)]), "—");
    }

    fn device(name: &str, is_default: bool) -> OutputDevice {
        OutputDevice {
            name: name.to_owned(),
            channels: 2,
            rates: vec![(44_100, 48_000)],
            is_default,
        }
    }

    #[test]
    fn with_no_saved_device_the_system_default_row_is_the_chosen_one() {
        let mut app = App::new(AudioOutputSettings::default());
        let dir = tempfile::TempDir::new().unwrap();
        app.untitled_base = dir.path().join("untitled");
        app.dialog = Some(Dialog::AudioOutput(AudioForm {
            host: None,
            hosts: Vec::new(),
            devices: DeviceList::Ready(vec![device("Speakers", true), device("USB", false)]),
            device: None,
            inputs: Vec::new(),
            input_device: None,
            buffer_frames: 256,
            banner: None,
            error: None,
            rate: 48_000,
        }));
        let Some(Dialog::AudioOutput(form)) = &app.dialog else {
            panic!("the card is open");
        };
        assert!(
            form.device.is_none(),
            "None is what the default row shows as selected"
        );
        assert!(can_use(form));

        app.audio_device_picked("USB".to_owned());
        app.audio_default_picked();
        let Some(Dialog::AudioOutput(form)) = &app.dialog else {
            panic!("the card is open");
        };
        assert!(
            form.device.is_none(),
            "clicking the default row clears the choice"
        );
    }

    #[test]
    fn a_buffer_lasts_frames_over_rate() {
        assert_eq!(buffer_milliseconds(128, 48_000), "2.7 ms");
    }
}
