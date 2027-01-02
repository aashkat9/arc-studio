//! The audio buffers handed to a plugin, one per channel it declared. The first port is the
//! main one and carries the track's stereo signal. Another gets the signal of its side input,
//! or silence marked as constant.

use clack_host::prelude::*;
use daw_dsp::SideBuffer;

/// The most channels one port may have.
pub(crate) const MAX_CHANNELS_PER_PORT: u32 = 64;

pub(crate) struct Ports {
    buffers: Vec<Vec<Vec<f32>>>,
    ports: AudioPorts,
    /// Whether the last block gave each port a signal.
    fed: Vec<bool>,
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
            fed: vec![false; buffers.len()],
            buffers,
        }
    }

    /// Gives each port named in `side` that signal, the main port a stereo block otherwise,
    /// and silences the rest.
    pub(crate) fn fill(&mut self, left: &[f32], right: &[f32], side: &[SideBuffer]) {
        let frames = left.len();
        for (port_index, port) in self.buffers.iter_mut().enumerate() {
            for channel in port.iter_mut() {
                channel[..frames].fill(0.0);
            }
            let source = match side.iter().find(|side| side.port as usize == port_index) {
                Some(side) => Some((&side.left[..frames], &side.right[..frames])),
                None => (port_index == 0).then_some((left, right)),
            };
            self.fed[port_index] = source.is_some();
            let Some((left, right)) = source else {
                continue;
            };
            match port.as_mut_slice() {
                [] => {}
                // A mono port hears both sides.
                [mono] => {
                    for ((sample, left), right) in mono.iter_mut().zip(left).zip(right) {
                        *sample = 0.5 * (left + right);
                    }
                }
                [first, second, ..] => {
                    first[..frames].copy_from_slice(left);
                    second[..frames].copy_from_slice(right);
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
        let ports = self.buffers.iter_mut().zip(&self.fed);
        self.ports
            .with_input_buffers(ports.map(|(port, &fed)| AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_input_only(port.iter_mut().map(
                    move |channel| {
                        let channel = &mut channel[..frames];
                        if fed {
                            InputChannel::variable(channel)
                        } else {
                            InputChannel::constant(channel)
                        }
                    },
                )),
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
        ports.fill(&[1.0, 0.0], &[0.0, 0.5], &[]);

        let (left, right) = ports.main_output(2).unwrap();

        assert_eq!(left, [0.5, 0.25]);
        assert_eq!(right, [0.5, 0.25]);
    }

    #[test]
    fn a_second_port_gets_silence() {
        let mut ports = Ports::new(&[2, 2], 1);
        ports.fill(&[1.0], &[1.0], &[]);

        assert_eq!(ports.buffers[0], [[1.0], [1.0]]);
        assert_eq!(ports.buffers[1], [[0.0], [0.0]]);
        let inputs = ports.inputs(1);
        let constant: Vec<u64> = inputs
            .as_raw_buffers()
            .iter()
            .map(|buffer| buffer.constant_mask)
            .collect();
        // clack-host 0.2.0 numbers the bits by port, not by channel, so only some are set.
        assert_eq!(constant[0], 0);
        assert_ne!(constant[1], 0);
    }
}
