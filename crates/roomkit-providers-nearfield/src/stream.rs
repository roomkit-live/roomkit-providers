//! One microphone's recurrent state and audio timing.
use crate::{
    frames::{BINS, Frames},
    model::Model,
};
use ort::{session::Session, value::TensorRef};
use roomkit::ChannelError;

const STATE: [usize; 3] = [4, 64, 128];

pub(crate) struct Stream {
    network: Network,
    frames: Frames,
}

struct Network {
    session: Session,
    state: Vec<f32>,
}

impl Stream {
    pub(crate) fn load(model: &Model) -> Result<Self, ChannelError> {
        Ok(Self {
            network: Network {
                session: model.open()?,
                state: vec![0.0; STATE.iter().product()],
            },
            frames: Frames::new(model.lookahead),
        })
    }

    pub(crate) fn reset(&mut self) {
        self.network.state.fill(0.0);
        self.frames.reset();
    }

    pub(crate) fn process(&mut self, pcm: &[u8]) -> Result<Vec<u8>, ChannelError> {
        let network = &mut self.network;
        let result = self
            .frames
            .process(pcm, |heard, finishing| network.run(heard, finishing));
        if result.is_err() {
            // The pipeline forwards this block unchanged. Start the next one on a clean state.
            self.reset();
        }
        result
    }
}

impl Network {
    /// Hear new spectra and write the caller's part of the ones to finish.
    fn run(&mut self, heard: &[f32], finishing: &[f32]) -> Result<Vec<f32>, ChannelError> {
        let shape = [heard.len() / (BINS * 2), BINS, 2];
        let outputs = self.session.run(ort::inputs![
            "x" => TensorRef::from_array_view((shape, heard))?,
            "xd" => TensorRef::from_array_view((shape, finishing))?,
            "state" => TensorRef::from_array_view((STATE, self.state.as_slice()))?,
        ])?;
        let (_, isolated) = outputs
            .get("y")
            .ok_or("Nearfield returned no audio")?
            .try_extract_tensor::<f32>()?;
        let (_, state) = outputs
            .get("new_state")
            .ok_or("Nearfield returned no state")?
            .try_extract_tensor::<f32>()?;
        if isolated.len() != heard.len() || state.len() != self.state.len() {
            return Err("Nearfield returned tensors of another shape".into());
        }
        self.state.copy_from_slice(state);
        Ok(isolated.to_vec())
    }
}
