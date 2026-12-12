//! A native draft retains each attachment until the runtime accepts the message. This also lets a
//! stopped turn return binary attachments to the right composer without writing them to the journal.
use crate::control::IMAGES_MAX;
use crate::inputs::attachments::bounded_read;
use crate::runtime::images::{image_mime, image_part};
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

pub const IMAGE_LIMIT: usize = 4_000_000;
const TEXT_LIMIT: usize = 200_000;
static TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(^Makefile$|^Dockerfile$|^LICENSE$|^README$|^Gemfile$|^Procfile$|",
        r"\.(txt|md|markdown|rst|log|csv|tsv|json|jsonl|ya?ml|toml|ini|cfg|conf|env|xml|html?|css|",
        r"scss|less|js|mjs|cjs|jsx|ts|tsx|py|rb|go|rs|java|kt|kts|swift|c|h|cc|cpp|hpp|cs|m|mm|php|pl|lua|r|sql|sh|",
        r"bash|zsh|fish|ps1|bat|vue|svelte|tex|bib|diff|patch|proto|graphql|gradle|make|mk|cmake|dockerfile|",
        r"gitignore|lock)$)"
    ))
    .unwrap()
});

#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    Image { name: String, data: Arc<[u8]>, hash: String },
    Text { name: String, data: Arc<str> },
    Local(PathBuf),
}

pub fn quote_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if text.contains(char::is_whitespace) {
        Value::String(text.into_owned()).to_string()
    } else {
        text.into_owned()
    }
}

impl Attachment {
    pub fn image(name: &str, data: Vec<u8>) -> Result<Self, String> {
        if data.len() > IMAGE_LIMIT {
            return Err(format!("{name} is larger than 4 MB."));
        }
        if image_mime(&data).is_empty() {
            return Err(format!("{name} is not a supported image."));
        }
        Ok(Self::Image { name: name.into(), hash: crate::util::sha_hex(&data), data: data.into() })
    }

    /// Only explicitly selected text and images may be read. Other formats travel as local paths.
    pub fn read(path: &Path) -> Result<Self, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let image = matches!(ext.as_str(), "png" | "gif" | "jpg" | "jpeg" | "webp");
        if (!image && !TEXT.is_match(&name)) || path.is_dir() {
            return Ok(Self::Local(path.to_owned()));
        }
        let max = if image { IMAGE_LIMIT } else { TEXT_LIMIT };
        let bytes = bounded_read(path, max).map_err(|e| format!("{name}: {e}"))?;
        if image {
            return Self::image(&name, bytes);
        }
        if bytes.len() > TEXT_LIMIT {
            return Err(format!("{name} is larger than 200 KB."));
        }
        let text = std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| !s.contains('\0'))
            .ok_or_else(|| format!("{name} is not a UTF-8 text file."))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Ok(Self::Text { name: name.into_owned(), data: text.into() })
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Image { name, .. } | Self::Text { name, .. } => name,
            Self::Local(path) => path.file_name().and_then(|s| s.to_str()).unwrap_or("Local file"),
        }
    }

    fn block(&self) -> Option<String> {
        match self {
            Self::Image { .. } => None,
            Self::Local(path) => Some(quote_path(path)),
            Self::Text { name, data } => {
                let n = data.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(n.max(2) + 1);
                let lang = name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext)
                    .filter(|ext| ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let text = data.strip_suffix('\n').unwrap_or(data);
                Some(format!("{name}:\n{fence}{lang}\n{text}\n{fence}"))
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub files: Vec<Attachment>,
}

impl Draft {
    pub fn plain(text: &str) -> Self {
        Self { text: text.into(), files: vec![] }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    pub fn images(&self) -> impl Iterator<Item = &[u8]> {
        self.files.iter().filter_map(|f| match f {
            Attachment::Image { data, .. } => Some(data.as_ref()),
            _ => None,
        })
    }

    pub fn attach(&mut self, item: Attachment) -> Result<(), String> {
        if matches!(&item, Attachment::Local(_)) && self.files.contains(&item) {
            return Ok(());
        }
        if matches!(&item, Attachment::Image { .. }) && self.images().count() >= IMAGES_MAX {
            return Err("Eight images at most".into());
        }
        self.files.push(item);
        Ok(())
    }

    pub fn label(&self) -> String {
        if self.files.is_empty() {
            self.text.trim().to_owned()
        } else {
            let files = self.files.iter().map(Attachment::name).collect::<Vec<_>>().join(", ");
            format!("{}\n{files}", self.text.trim()).trim().to_owned()
        }
    }

    pub(super) fn parts(&self) -> Result<(String, Vec<Value>), String> {
        let mut images = vec![];
        for data in self.images() {
            if images.len() == IMAGES_MAX {
                return Err("Eight images at most".into());
            }
            if data.len() > IMAGE_LIMIT {
                return Err("An image is larger than 4 MB.".into());
            }
            images.push(image_part(data).ok_or("An image could not be read.")?);
        }
        let mut blocks = vec![];
        if !self.text.trim().is_empty() {
            blocks.push(self.text.trim().to_owned());
        }
        blocks.extend(self.files.iter().filter_map(Attachment::block));
        let text = if blocks.is_empty() { "(see the image)".into() } else { blocks.join("\n\n") };
        Ok((text, images))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_desktop_fences_and_keep_other_formats_as_paths() {
        let mut draft = Draft::plain(" Review this ");
        let local = Attachment::Local("Réunion notes.pdf".into());
        draft.attach(Attachment::Text { name: "example.MD".into(), data: "```rs\nlet x = 3;\n```\n".into() }).unwrap();
        draft.attach(local.clone()).unwrap();
        draft.attach(local).unwrap();
        assert_eq!(
            draft.parts().unwrap().0,
            concat!("Review this\n\nexample.MD:\n````md\n```rs\nlet x = 3;\n```\n````\n\n", "\"Réunion notes.pdf\"")
        );
        assert_eq!(draft.files.len(), 2);
        assert!(matches!(Attachment::read(Path::new("inaccessible.xlsx")), Ok(Attachment::Local(_))));
    }

    #[test]
    fn check_size_type_and_count_before_sending() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, data) in [("bad.png", b"wrong".to_vec()), ("file.rs", vec![0]), ("file.md", vec![b'a'; 200001])] {
            let path = tmp.path().join(name);
            std::fs::write(&path, data).unwrap();
            assert!(Attachment::read(&path).is_err());
        }
        let good = tmp.path().join("Makefile");
        std::fs::write(&good, "test:").unwrap();
        assert!(matches!(Attachment::read(&good), Ok(Attachment::Text { .. })));
        let image = Attachment::image("ok.gif", b"GIF89apicture".to_vec()).unwrap();
        let mut draft = Draft::default();
        for _ in 0..IMAGES_MAX {
            draft.attach(image.clone()).unwrap();
        }
        assert!(draft.attach(image).is_err());
        assert!(Attachment::image("big.png", vec![0; 4_000_001]).is_err());
    }
}
