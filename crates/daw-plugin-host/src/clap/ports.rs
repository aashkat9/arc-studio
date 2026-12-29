//! The audio buffers handed to a plugin, one per channel it declared. The first port is the
//! main one and carries the track's stereo signal; any other gets silence and is not heard.

use clack_host::prelude::*;

/// The most channels one port may have.
pub(crate) const MAX_CHANNELS_PER_PORT: u32 = 64;

pub(crate) struct Ports {
    buffers: Vec<Vec<Vec<f32>>>,
    ports: AudioPorts,
}

impl Ports {
    /// `channels` holds the channel count of each port.
    pub(crate) fn new(channels: &[u32], max_frames: usize) -> Self {
        let buffers: Vec<Vec<Vec<f32>>> = channels
            .iter()
            .map(|&count| (0..count).map(|_| vec![0.0; max_frames]).collect())
            .collect();
        let total = buffers.iter().map(Vec::len).sum();
        Self {
            ports: AudioPorts::with_capacity(total, buffers.len()),
            buffers,
        }
    }

    /// Fills the main port from a stereo block and silences the rest.
    pub(crate) fn fill(&mut self, left: &[f32], right: &[f32]) {
        let frames = left.len();
        for (port_index, port) in self.buffers.iter_mut().enumerate() {
            for (channel_index, channel) in port.iter_mut().enumerate() {
                channel[..frames].fill(0.0);
                if port_index != 0 {
                    continue;
                }
                match channel_index {
                    0 => channel[..frames].copy_from_slice(left),
                    1 => channel[..frames].copy_from_slice(right),
                    _ => {}
                }
            }
            // A mono port hears both sides.
            if port_index == 0 && port.len() == 1 {
                for ((sample, left), right) in port[0].iter_mut().zip(left).zip(right) {
                    *sample = 0.5 * (left + right);
                }
            }
        }
    }

    /// The main port's signal as stereo, or `None` when the plugin has no output.
    pub(crate) fn main_output(&self, frames: usize) -> Option<(&[f32], &[f32])> {
        let port = self.buffers.first()?;
        let left = port.first()?;
        let right = port.get(1).unwrap_or(left);
        Some((&left[..frames], &right[..frames]))
    }

    pub(crate) fn inputs(&mut self, frames: usize) -> InputAudioBuffers<'_> {
        self.ports
            .with_input_buffers(self.buffers.iter_mut().map(|port| {
                AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_input_only(
                        port.iter_mut()
                            .map(move |channel| InputChannel::variable(&mut channel[..frames])),
                    ),
                }
            }))
    }

    pub(crate) fn outputs(&mut self, frames: usize) -> OutputAudioBuffers<'_> {
        self.ports
            .with_output_buffers(self.buffers.iter_mut().map(|port| AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_output_only(
                    port.iter_mut().map(move |channel| &mut channel[..frames]),
                ),
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(channels: &[u32]) -> Vec<usize> {
        let mut ports = Ports::new(channels, 8);
        let inputs = ports.inputs(8);
        inputs
            .as_raw_buffers()
            .iter()
            .map(|buffer| buffer.channel_count as usize)
            .collect()
    }

    #[test]
    fn a_plugin_gets_the_channels_it_declared() {
        assert_eq!(declared(&[1]), [1]);
        assert_eq!(declared(&[2]), [2]);
        assert_eq!(declared(&[2, 1]), [2, 1]);
    }

    #[test]
    fn a_mono_port_hears_the_average() {
        let mut ports = Ports::new(&[1], 2);
        ports.fill(&[1.0, 0.0], &[0.0, 0.5]);

        let (left, right) = ports.main_output(2).unwrap();

        assert_eq!(left, [0.5, 0.25]);
        assert_eq!(right, [0.5, 0.25]);
    }

    #[test]
    fn a_second_port_gets_silence() {
        let mut ports = Ports::new(&[2, 2], 1);
        ports.fill(&[1.0], &[1.0]);

        assert_eq!(ports.buffers[0], [[1.0], [1.0]]);
        assert_eq!(ports.buffers[1], [[0.0], [0.0]]);
    }
}
