//! The voices of the service and those an account made.
use crate::{Result, service::Service};
use roomkit::voice::VoiceInfo;
use serde_json::{Value, json};

pub(crate) const PATH: &str = "api/v1/services/audio/tts/customization";
const PAGE: usize = 100;
/// An account holds at most 1000 voices.
const PAGES: usize = 10;

/// ID, name, gender and what the service recommends the voice for.
#[rustfmt::skip]
const VOICES: &[(&str, &str, &str, &str)] = &[
    ("longanlingxin_v4", "Longan Lingxin", "female", "Social companionship (flagship voice)"),
    ("longanlingxi_v4", "Longan Lingxi", "female", "Social companionship (premium Chinese voice)"),
    ("longanfengyue_v4", "Longan Fengyue", "female", "Social companionship (premium Chinese voice)"),
    ("tangxiaoning_v4", "Tang Xiaoning", "female", "Young girl"),
    ("longanhuan_v4", "Longan Huan", "female", "Social companionship"),
    ("xunanchuan_v4", "Xu Nanchuan", "male", "Social companionship"),
    ("fangqingyue_v4", "Fang Qingyue", "female", "Sports commentary"),
    ("hanjinzhou_v4", "Han Jinzhou", "male", "Sports commentary"),
    ("heyaochen_v4", "He Yaochen", "male", "Sports commentary"),
    ("zhouzhiheng_v4", "Zhou Zhiheng", "male", "Sports commentary"),
    ("chenganhe_v4", "Cheng Anhe", "female", "Customer service"),
    ("linyujia_v4", "Lin Yujia", "female", "Customer service"),
    ("qiaoqingyou_v4", "Qiao Qingyou", "female", "Customer service"),
    ("suyuan_v4", "Su Yuan", "female", "Customer service"),
    ("fangtinglan_v4", "Fang Tinglan", "female", "Customer service"),
    ("chenzhaoyang_v4", "Chen Zhaoyang", "male", "Customer service"),
    ("liangmoheng_v4", "Liang Moheng", "male", "Storytelling"),
    ("suhuaining_v4", "Su Huaining", "female", "Audiobooks"),
    ("chengshuyan_v4", "Cheng Shuyan", "male", "Audiobooks"),
    ("Ethan_v4", "Ethan", "male", "Male English voice"),
    ("Claire_v4", "Claire", "female", "Female English voice"),
    ("Beth_v4", "Beth", "female", "Female American English voice"),
    ("Cally_v4", "Cally", "female", "Female American English voice"),
    ("Abby_v4", "Abby", "female", "Female American English voice"),
    ("xuyanchu_v4", "Xu Yanchu", "female", "News reading, Audiobooks"),
    ("wenhuaizhi_v4", "Wen Huaizhi", "female", "News reading, Audiobooks, Advertising and marketing, Customer service assistant, Narration"),
    ("huozhuoshi_v4", "Huo Zhuoshi", "male", "Audiobooks, Advertising and marketing, Narration"),
    ("longxiaoxia_v4", "Long Xiaoxia", "female", "Voice assistant"),
    ("yuxiaoyun_v4", "Yu Xiaoyun", "female", "Advertising and marketing, Radio broadcasting, Customer service assistant, Narration"),
    ("anmingyuan_v4", "An Mingyuan", "male", "Advertising and marketing, Audiobooks, Narration"),
    ("longling_v4", "Long Ling", "female", "Child voice"),
    ("longniuniu_v4", "Long Niuniu", "male", "Consumer electronics - children's audiobooks"),
    ("longxiu_v4", "Long Xiu", "male", "Audiobooks"),
];

pub(super) fn presets() -> Vec<VoiceInfo> {
    VOICES
        .iter()
        .map(|&(id, name, gender, purpose)| {
            let mut voice = VoiceInfo::new(id);
            voice.name = Some(name.into());
            voice.gender = Some(gender.into());
            voice.description = Some(purpose.into());
            // Every voice speaks every language. This is the one it is at home in.
            let english = purpose.contains("English");
            voice.language = Some(if english { "en" } else { "zh" }.into());
            if purpose.contains("American") {
                voice.accent = Some("american".into());
            }
            voice
        })
        .collect()
}

/// The voices an account cloned or designed for `model`, once they are ready.
pub(super) async fn custom(service: &Service, model: &str) -> Result<Vec<VoiceInfo>> {
    let mut voices = Vec::new();
    for page in 0..PAGES {
        let request = json!({
            "model": "voice-enrollment",
            "input": {"action": "list_voice", "page_index": page, "page_size": PAGE},
        });
        let answer = service.post(PATH, &request).await?;
        let rows = answer
            .pointer("/output/voice_list")
            .and_then(Value::as_array);
        let rows = rows.map(Vec::as_slice).unwrap_or_default();
        voices.extend(rows.iter().filter_map(|row| ready(row, model)));
        if rows.len() < PAGE {
            break;
        }
    }
    Ok(voices)
}

fn ready(row: &Value, model: &str) -> Option<VoiceInfo> {
    let field = |name: &str| row.get(name).and_then(Value::as_str);
    if field("target_model") != Some(model) || field("status") != Some("OK") {
        return None;
    }
    field("voice_id").map(|id| describe(id, model))
}

/// The service names a voice `{model}-{name}-{unique ID}`.
pub(crate) fn describe(id: &str, model: &str) -> VoiceInfo {
    let mut voice = VoiceInfo::new(id);
    voice.name = id
        .strip_prefix(model)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.split('-').next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    voice
}
