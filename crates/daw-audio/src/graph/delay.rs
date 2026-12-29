//! A fixed delay, as compensation puts on a connection.

/// A stereo delay line of fixed length, allocated once. A length of zero passes frames
/// through unchanged.
#[derive(Debug)]
pub(crate) struct DelayLine {
    left: Vec<f32>,
    right: Vec<f32>,
    position: usize,
}

impl DelayLine {
    pub fn new(delay_frames: u32) -> Self {
        Self {
            left: vec![0.0; delay_frames as usize],
            right: vec![0.0; delay_frames as usize],
            position: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.left.len()
    }

    /// Empties the line, so the next frames come out as silence.
    pub fn clear(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.position = 0;
    }

    /// Takes in one frame and returns the one from `delay_frames` frames ago.
    pub fn exchange(&mut self, left: f32, right: f32) -> (f32, f32) {
        let (Some(old_left), Some(old_right)) = (
            self.left.get_mut(self.position),
            self.right.get_mut(self.position),
        ) else {
            return (left, right);
        };
        let delayed = (*old_left, *old_right);
        *old_left = left;
        *old_right = right;
        self.position += 1;
        if self.position == self.left.len() {
            self.position = 0;
        }
        delayed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delay_line_returns_each_frame_after_its_length() {
        let mut line = DelayLine::new(3);

        let outputs: Vec<f32> = (1..=6)
            .map(|n| line.exchange(n as f32, -(n as f32)).0)
            .collect();

        assert_eq!(outputs, [0.0, 0.0, 0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn a_zero_length_delay_line_passes_frames_through() {
        let mut line = DelayLine::new(0);

        assert_eq!(line.exchange(0.5, -0.5), (0.5, -0.5));
    }
}
