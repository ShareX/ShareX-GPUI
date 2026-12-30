//! The script models that are not part of the install, pinned to what the app and the tests may download. No network
//! code here: the app downloads them, into a folder it then passes to [`crate::recognize`].

use std::path::Path;

/// One file of a model, as it is at the pinned revision.
#[derive(Debug)]
pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// A script model on Hugging Face.
#[derive(Debug)]
pub struct DownloadableModel {
    /// The model's folder name in a models folder.
    pub name: &'static str,
    /// The repository and commit the files are taken from, never a branch.
    pub repository: &'static str,
    pub revision: &'static str,
    pub files: [ModelFile; 2],
}

impl DownloadableModel {
    pub fn url(&self, file: &ModelFile) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.repository, self.revision, file.name)
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    /// Whether the models folder has both files of this model.
    pub fn is_installed(&self, models_folder: &Path) -> bool {
        crate::installed_model_folder(models_folder, self.name).is_some()
    }
}

pub const CYRILLIC_MODEL: DownloadableModel = DownloadableModel {
    name: "cyrillic_PP-OCRv5_mobile_rec",
    repository: "PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx",
    revision: "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
    files: [
        ModelFile { name: "inference.onnx", size: 8_048_799, sha256: "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5" },
        ModelFile { name: "inference.yml", size: 6_991, sha256: "5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501" },
    ],
};

pub const KOREAN_MODEL: DownloadableModel = DownloadableModel {
    name: "korean_PP-OCRv5_mobile_rec",
    repository: "PaddlePaddle/korean_PP-OCRv5_mobile_rec_onnx",
    revision: "5c6f574b8e2230adf4287b33e736d71b9fabd28e",
    files: [
        ModelFile { name: "inference.onnx", size: 13_418_787, sha256: "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08" },
        ModelFile { name: "inference.yml", size: 96_039, sha256: "f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998" },
    ],
};

pub const DOWNLOADABLE_MODELS: [&DownloadableModel; 2] = [&CYRILLIC_MODEL, &KOREAN_MODEL];
