use fontdb::{Database, Family, Query};
use roomkit::ChannelError;
use swash::FontRef;

pub(super) struct Typeface {
    data: Vec<u8>,
    index: usize,
}

impl std::fmt::Debug for Typeface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typeface")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl Typeface {
    pub(super) fn face(&self) -> Result<FontRef<'_>, ChannelError> {
        FontRef::from_index(&self.data, self.index).ok_or_else(|| "invalid overlay font".into())
    }
    pub(super) fn load() -> Result<Self, ChannelError> {
        let mut db = Database::new();
        db.load_system_fonts();
        let preferred = ["DejaVu Sans", "Arial", "Liberation Sans", "Noto Sans"]
            .into_iter()
            .filter_map(|family| {
                db.query(&Query {
                    families: &[Family::Name(family)],
                    ..Default::default()
                })
            });
        for id in preferred.chain(db.faces().map(|face| face.id)) {
            if let Some(Some(font)) = db.with_face_data(id, |data, index| {
                let index = usize::try_from(index).ok()?;
                let map = FontRef::from_index(data, index)?.charmap();
                ['A', 'é', 'ç']
                    .into_iter()
                    .all(|c| map.map(c) != 0)
                    .then(|| Self {
                        data: data.to_vec(),
                        index,
                    })
            }) {
                return Ok(font);
            }
        }
        Err("install a Latin font such as DejaVu Sans for video text overlays".into())
    }
}
