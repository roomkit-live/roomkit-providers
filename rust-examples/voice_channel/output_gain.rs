//! An optional PCM gain on speech delivered to the speaker.
use roomkit::{
    ChannelError,
    voice::{AudioFrame, AudioPostProcessor, pipeline::AudioPipelineConfig},
};
use std::{env, sync::Arc};

#[derive(Debug)]
pub(super) struct Gain(f64);
impl Gain {
    pub(super) fn from_db(db: f64) -> Result<Self, ChannelError> {
        if !db.is_finite() || db > 0.0 {
            return Err(
                "VOICE_OUTPUT_GAIN_DB must be a finite attenuation in dB (0 or less)".into(),
            );
        }
        Ok(Self(10_f64.powf(db / 20.0)))
    }
}

impl AudioPostProcessor for Gain {
    fn name(&self) -> &'static str {
        "OutputGain"
    }

    fn process(&self, frame: &AudioFrame, _: &str) -> Result<AudioFrame, ChannelError> {
        if frame.sample_width != 2 {
            return Err("output gain expects PCM16".into());
        }
        let data = frame
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|bytes| {
                let sample = f64::from(i16::from_le_bytes(*bytes)) * self.0;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "rounded attenuated PCM16 is in range"
                )]
                let sample = sample.round() as i16;
                sample.to_le_bytes()
            })
            .collect::<Vec<_>>();
        Ok(AudioFrame {
            data: data.into(),
            ..frame.clone()
        })
    }
}

pub(super) fn configure(pipeline: &mut AudioPipelineConfig) -> Result<(), ChannelError> {
    match env::var("VOICE_OUTPUT_GAIN_DB") {
        Ok(text) => {
            let db: f64 = text.parse()?;
            pipeline.postprocessors.push(Arc::new(Gain::from_db(db)?));
            println!("RoomKit output gain | {db} dB");
        }
        Err(env::VarError::NotPresent) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
