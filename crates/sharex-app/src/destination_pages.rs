//! The pages of the Destination settings window, as data: the C# window's navigation
//! (`DestinationSettingsViewModel.Categories`) and what `DestinationSettingsPageBuilder` puts on each page. The builder
//! reflects over `UploadersConfig`: a page takes the properties whose names start with its prefixes, in declaration
//! order, and gives each one an editor chosen by its type. Rust has no reflection, so [`CONFIG`] lists the properties
//! of `legacy/ShareX.UploadersLib/UploadersConfig.cs` and of the classes they hold (a test compares the list with that
//! file), and the values are read and written directly on `UploadersConfig` via typed field accessors
//! ([`crate::destination_fields`]).
//!
//! No window and no GPUI here; [`crate::destination_settings`] draws it.

use crate::destination_fields as fields;
use crate::destination_form::format_label;
use serde_json::Value;
use sharex_icons::app as i;
use sharex_l10n::uploaders as s;
use sharex_uploaders::UploadersConfig;
use sharex_uploaders::legacy_secrets as legacy;

/// What a property holds, which decides its editor (`CreateEditor`).
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// A check box.
    Bool,
    /// A text box.
    Text,
    /// A number box for an `int`.
    Int { min: i64, max: i64 },
    /// A number box for a `decimal`.
    Float,
    /// A drop-down of an enum's values.
    Choice(&'static Choices),
    /// An `int` that picks an item of a list, shown as a drop-down of the list (`TryCreateSelectionEditor`).
    Selection(Accounts),
    /// A class: a card of its simple members.
    Object(&'static [Member]),
    /// A list of accounts: a card with the list, its buttons and the selected account's members (`BuildListEditor`).
    List(Accounts),
    /// An `OAuthUserInfo`, an authentication member the pages never show.
    UserInfo,
    /// `[Browsable(false)]`, or a type no destination page reaches.
    Hidden,
}

/// The two account lists of `UploadersConfig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accounts {
    Ftp,
    SharedFolder,
}

impl Accounts {
    /// The list's property name.
    pub fn property(self) -> &'static str {
        match self {
            Accounts::Ftp => "FTPAccountList",
            Accounts::SharedFolder => "LocalhostAccountList",
        }
    }

    /// The account's members, in the order of its class.
    pub fn members(self) -> &'static [Member] {
        match self {
            Accounts::Ftp => FTP_ACCOUNT,
            Accounts::SharedFolder => LOCALHOST_ACCOUNT,
        }
    }

    /// How many accounts the list holds.
    pub fn len(self, config: &UploadersConfig) -> usize {
        match self {
            Accounts::Ftp => config.ftp_account_list.len(),
            Accounts::SharedFolder => config.localhost_account_list.len(),
        }
    }

    /// What the list and the drop-downs show for each account (the class's `ToString`).
    pub fn titles(self, config: &UploadersConfig) -> Vec<String> {
        match self {
            Accounts::Ftp => config.ftp_account_list.iter().map(|a| a.display_name()).collect(),
            Accounts::SharedFolder => config
                .localhost_account_list
                .iter()
                .map(|a| format!("{} - {}:{}", a.name.as_deref().unwrap_or(""), a.localhost_root.as_deref().unwrap_or(""), a.port))
                .collect(),
        }
    }

    /// Add: a new account as the C# constructor makes it.
    pub fn add(self, config: &mut UploadersConfig) {
        match self {
            Accounts::Ftp => config.ftp_account_list.push(Default::default()),
            Accounts::SharedFolder => {
                let mut account = sharex_uploaders::config::LocalhostAccount {
                    name: Some("New account".into()),
                    localhost_root: Some(String::new()),
                    port: 80,
                    sub_folder_path: Some(String::new()),
                    http_home_path: Some(String::new()),
                    http_home_path_auto_add_sub_folder_path: true,
                    ..Default::default()
                };
                account.other.insert("RemoteProtocol".into(), Value::String("file".into()));
                config.localhost_account_list.push(account);
            }
        }
        self.clamp_selections(config);
    }

    /// Duplicate: a copy of account `index` at the end of the list, carrying any remembered secret provenance.
    pub fn duplicate(self, config: &mut UploadersConfig, index: usize) {
        let dest_index = match self {
            Accounts::Ftp => {
                let Some(copy) = config.ftp_account_list.get(index).cloned() else {
                    return;
                };
                let dest = config.ftp_account_list.len();
                config.ftp_account_list.push(copy);
                dest
            }
            Accounts::SharedFolder => {
                let Some(copy) = config.localhost_account_list.get(index).cloned() else {
                    return;
                };
                let dest = config.localhost_account_list.len();
                config.localhost_account_list.push(copy);
                dest
            }
        };
        config.legacy_secrets.duplicate_list_item(self.property(), index, dest_index);
        self.clamp_selections(config);
    }

    /// Remove: drops account `index` and adjusts the three `Selected*` indices and preserved `LegacySecrets` pointers.
    pub fn remove(self, config: &mut UploadersConfig, index: usize) {
        if index >= self.len(config) {
            return;
        }
        config.legacy_secrets.remove_list_item(self.property(), index);
        match self {
            Accounts::Ftp => {
                config.ftp_account_list.remove(index);
                let new_len = config.ftp_account_list.len();
                for sel in [&mut config.ftp_selected_image, &mut config.ftp_selected_text, &mut config.ftp_selected_file] {
                    adjust_selected_after_remove(sel, index, new_len);
                }
            }
            Accounts::SharedFolder => {
                config.localhost_account_list.remove(index);
                let new_len = config.localhost_account_list.len();
                for sel in [&mut config.localhost_selected_images, &mut config.localhost_selected_text, &mut config.localhost_selected_files] {
                    adjust_selected_after_remove(sel, index, new_len);
                }
            }
        }
    }

    /// Clamps out-of-range stored `Selected*` indices (`DestinationSettingsPageBuilder.TryCreateSelectionEditor`):
    /// `-1` when the list is empty, `0` when negative or `>= len`.
    pub fn clamp_selections(self, config: &mut UploadersConfig) -> bool {
        let len = self.len(config);
        let mut changed = false;
        match self {
            Accounts::Ftp => {
                for sel in [&mut config.ftp_selected_image, &mut config.ftp_selected_text, &mut config.ftp_selected_file] {
                    changed |= clamp_selection(sel, len);
                }
            }
            Accounts::SharedFolder => {
                for sel in [&mut config.localhost_selected_images, &mut config.localhost_selected_text, &mut config.localhost_selected_files] {
                    changed |= clamp_selection(sel, len);
                }
            }
        }
        changed
    }
}

fn clamp_selection(sel: &mut i32, len: usize) -> bool {
    let next = if len == 0 {
        -1
    } else if *sel < 0 || *sel as usize >= len {
        0
    } else {
        *sel
    };
    let changed = *sel != next;
    *sel = next;
    changed
}

fn adjust_selected_after_remove(sel: &mut i32, index: usize, new_len: usize) {
    if new_len == 0 {
        *sel = -1;
    } else if i32::try_from(index).is_ok_and(|removed| *sel > removed) {
        *sel -= 1;
        clamp_selection(sel, new_len);
    } else {
        clamp_selection(sel, new_len);
    }
}

/// Clamps all selection drop-down indices (`FTPSelected*`, `LocalhostSelected*`, `PushbulletSettings.SelectedDevice`)
/// when Destination Settings builds its pages (`DestinationSettingsPageBuilder.cs:766-770`).
pub fn clamp_selections(config: &mut UploadersConfig) -> bool {
    let mut changed = Accounts::Ftp.clamp_selections(config);
    changed |= Accounts::SharedFolder.clamp_selections(config);
    changed |= clamp_selection(&mut config.pushbullet_settings.selected_device, config.pushbullet_settings.device_list.len());
    changed
}

/// Clamps selection indices belonging to `page`.
pub fn clamp_page_selections(page: &str, config: &mut UploadersConfig) -> bool {
    match page {
        "ftp" => Accounts::Ftp.clamp_selections(config),
        "shared-folder" => Accounts::SharedFolder.clamp_selections(config),
        "pushbullet" => clamp_selection(&mut config.pushbullet_settings.selected_device, config.pushbullet_settings.device_list.len()),
        _ => false,
    }
}

/// An enum of the settings: its C# name and its values, each with the text of its `[Description]`, or its name.
#[derive(Debug, PartialEq, Eq)]
pub struct Choices {
    pub type_name: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

impl Choices {
    /// `GetLocalizedDescription`: the string `<type>_<value>`, else the description.
    pub fn labels(&self) -> Vec<String> {
        self.values
            .iter()
            .map(|(value, description)| {
                sharex_l10n::tr_name(s::CATALOG, &format!("{}_{value}", self.type_name)).unwrap_or(description).to_string()
            })
            .collect()
    }

    /// The position of `value`; the first one when the settings hold another.
    pub fn index_of(&self, value: &str) -> usize {
        self.values.iter().position(|(v, _)| *v == value).unwrap_or(0)
    }
}

/// One property of `UploadersConfig` or of a class it holds.
#[derive(Debug)]
pub struct Member {
    pub name: &'static str,
    pub kind: Kind,
    /// `[JsonEncrypt]`.
    pub encrypted: bool,
    /// `[Description]`, shown as the row's tooltip.
    pub description: Option<&'static str>,
}

const fn m(name: &'static str, kind: Kind) -> Member {
    Member { name, kind, encrypted: false, description: None }
}

/// A `[JsonEncrypt]` string.
const fn enc(name: &'static str) -> Member {
    Member { name, kind: Kind::Text, encrypted: true, description: None }
}

const fn tip(member: Member, description: &'static str) -> Member {
    Member { description: Some(description), ..member }
}

const INT: Kind = Kind::Int { min: i32::MIN as i64, max: i32::MAX as i64 };

static ACCOUNT_TYPE: Choices = Choices { type_name: "AccountType", values: &[("Anonymous", "Anonymous"), ("User", "User")] };
static IMGUR_THUMBNAIL: Choices = Choices {
    type_name: "ImgurThumbnailType",
    values: &[
        ("Small_Square", "Small_Square"),
        ("Big_Square", "Big_Square"),
        ("Small_Thumbnail", "Small_Thumbnail"),
        ("Medium_Thumbnail", "Medium_Thumbnail"),
        ("Large_Thumbnail", "Large_Thumbnail"),
        ("Huge_Thumbnail", "Huge_Thumbnail"),
    ],
};
static BOX_ACCESS: Choices = Choices {
    type_name: "BoxShareAccessLevel",
    values: &[
        ("Open", "Public - People with the link"),
        ("Company", "Company - People in your company"),
        ("Collaborators", "Collaborators - Invited people only"),
    ],
};
static YOUTUBE_PRIVACY: Choices =
    Choices { type_name: "YouTubeVideoPrivacy", values: &[("Public", "Public"), ("Unlisted", "Unlisted"), ("Private", "Private")] };
static PASTEBIN_PRIVACY: Choices =
    Choices { type_name: "PastebinPrivacy", values: &[("Public", "Public"), ("Unlisted", "Unlisted"), ("Private", "Private")] };
static PASTEBIN_EXPIRATION: Choices = Choices {
    type_name: "PastebinExpiration",
    values: &[("N", "N"), ("M10", "M10"), ("H1", "H1"), ("D1", "D1"), ("W1", "W1"), ("W2", "W2"), ("M1", "M1")],
};
static PRIVATEBIN_EXPIRATION: Choices = Choices {
    type_name: "PrivateBinExpiration",
    values: &[
        ("M5", "5min"),
        ("M10", "10min"),
        ("H1", "1hour"),
        ("D1", "1day"),
        ("W1", "1week"),
        ("M1", "1month"),
        ("Y1", "1year"),
        ("N", "never"),
    ],
};
static PRIVATEBIN_FORMAT: Choices = Choices {
    type_name: "PrivateBinFormat",
    values: &[("PlainText", "plaintext"), ("SyntaxHighlighting", "syntaxhighlighting"), ("Markdown", "markdown")],
};
static FTP_PROTOCOL: Choices =
    Choices { type_name: "FTPProtocol", values: &[("FTP", "FTP"), ("FTPS", "FTPS (FTP over SSL)"), ("SFTP", "SFTP (SSH FTP)")] };
static BROWSER_PROTOCOL: Choices = Choices {
    type_name: "BrowserProtocol",
    values: &[("http", "http://"), ("https", "https://"), ("ftp", "ftp://"), ("ftps", "ftps://"), ("file", "file://"), ("sftp", "sftp://")],
};
static FTPS_ENCRYPTION: Choices = Choices { type_name: "FTPSEncryption", values: &[("Explicit", "Explicit"), ("Implicit", "Implicit")] };
pub static S3_STORAGE_CLASS: Choices = Choices {
    type_name: "AmazonS3StorageClass",
    values: &[
        ("STANDARD", "Amazon S3 Standard"),
        ("STANDARD_IA", "Amazon S3 Standard-Infrequent Access"),
        ("ONEZONE_IA", "Amazon S3 One Zone-Infrequent Access"),
        ("INTELLIGENT_TIERING", "Amazon S3 Intelligent-Tiering"),
    ],
};

static IMAGE_SHACK: &[Member] = &[
    m("Username", Kind::Text),
    enc("Password"),
    m("IsPublic", Kind::Bool),
    m("Auth_token", Kind::Text),
    m("ThumbnailWidth", INT),
    m("ThumbnailHeight", INT),
];
static FLICKR: &[Member] = &[
    m("DirectLink", Kind::Bool),
    tip(m("Title", Kind::Text), "The title of the photo."),
    tip(m("Description", Kind::Text), "A description of the photo. May contain some limited HTML."),
    tip(m("Tags", Kind::Text), "A space-seperated list of tags to apply to the photo."),
    tip(m("IsPublic", Kind::Text), "Set to 0 for no, 1 for yes. Specifies who can view the photo."),
    tip(m("IsFriend", Kind::Text), "Set to 0 for no, 1 for yes. Specifies who can view the photo."),
    tip(m("IsFamily", Kind::Text), "Set to 0 for no, 1 for yes. Specifies who can view the photo."),
    tip(m("SafetyLevel", Kind::Text), "Set to 1 for Safe, 2 for Moderate, or 3 for Restricted."),
    tip(m("ContentType", Kind::Text), "Set to 1 for Photo, 2 for Screenshot, or 3 for Other."),
    tip(m("Hidden", Kind::Text), "Set to 1 to keep the photo in global search results, 2 to hide from public searches."),
];
static CHEVERETO: &[Member] = &[m("UploadURL", Kind::Text), enc("APIKey")];
static PASTEBIN: &[Member] = &[
    m("Username", Kind::Text),
    enc("Password"),
    m("Exposure", Kind::Choice(&PASTEBIN_PRIVACY)),
    m("Expiration", Kind::Choice(&PASTEBIN_EXPIRATION)),
    m("Title", Kind::Text),
    m("TextFormat", Kind::Text),
    enc("UserKey"),
    m("RawURL", Kind::Bool),
];
static PRIVATEBIN: &[Member] = &[
    m("Username", Kind::Text),
    enc("Password"),
    m("BurnAfterReading", Kind::Bool),
    m("Expiration", Kind::Choice(&PRIVATEBIN_EXPIRATION)),
    m("Format", Kind::Choice(&PRIVATEBIN_FORMAT)),
    m("CustomUrl", Kind::Text),
    enc("PastePassword"),
];
static SHARED_DRIVE: &[Member] = &[m("id", Kind::Text), m("name", Kind::Text)];
static FTP_ACCOUNT: &[Member] = &[
    tip(m("Name", Kind::Text), "Shown in the list as: Name - Server:Port"),
    tip(m("Protocol", Kind::Choice(&FTP_PROTOCOL)), "Connection protocol"),
    tip(m("Host", Kind::Text), "Host, e.g. google.com"),
    tip(m("Port", INT), "Port number"),
    m("Username", Kind::Text),
    enc("Password"),
    tip(m("IsActive", Kind::Bool), "Set true for active or false for passive"),
    tip(m("SubFolderPath", Kind::Text), "FTP sub folder path, example: Screenshots.\nYou can use name parsing: %y = year, %mo = month."),
    tip(m("BrowserProtocol", Kind::Choice(&BROWSER_PROTOCOL)), "Choose an appropriate protocol to be accessed by the browser"),
    tip(
        m("HttpHomePath", Kind::Text),
        "URL = HttpHomePath + SubFolderPath + FileName\nIf HttpHomePath is empty then URL = Host + SubFolderPath + FileName\n%host = Host",
    ),
    tip(m("HttpHomePathAutoAddSubFolderPath", Kind::Bool), "Automatically add sub folder path to end of http home path"),
    tip(m("HttpHomePathNoExtension", Kind::Bool), "Don't add file extension to URL"),
    tip(m("FTPSEncryption", Kind::Choice(&FTPS_ENCRYPTION)), "Type of SSL to use. Explicit is TLS, Implicit is SSL."),
    tip(m("FTPSCertificateLocation", Kind::Text), "Certificate file location. Optional setting."),
    tip(m("Keypath", Kind::Text), "Key location"),
    tip(enc("Passphrase"), "OpenSSH key passphrase"),
];
/// The FTP account member the URL preview follows.
pub const PREVIEW_AFTER: &str = "HttpHomePathNoExtension";
static LOCALHOST_ACCOUNT: &[Member] = &[
    tip(m("Name", Kind::Text), "Shown in the list as: Name - LocalhostRoot:Port"),
    tip(m("LocalhostRoot", Kind::Text), "Root folder, e.g. C:\\Inetpub\\wwwroot"),
    tip(m("Port", INT), "Port Number"),
    m("UserName", Kind::Text),
    enc("Password"),
    tip(
        m("SubFolderPath", Kind::Text),
        "Localhost Sub-folder Path, e.g. screenshots, %y = year, %mo = month. SubFolderPath will be automatically appended to HttpHomePath if HttpHomePath does not start with @",
    ),
    tip(
        m("HttpHomePath", Kind::Text),
        "HTTP Home Path, %host = Host e.g. google.com without http:// because you choose that in Remote Protocol.\nURL = HttpHomePath + SubFolderPath + FileName\nURL = Host + SubFolderPath + FileName (if HttpHomePath is empty)",
    ),
    tip(m("HttpHomePathAutoAddSubFolderPath", Kind::Bool), "Automatically add sub folder path to end of http home path"),
    tip(m("HttpHomePathNoExtension", Kind::Bool), "Don't add file extension to URL"),
    tip(
        m("RemoteProtocol", Kind::Choice(&BROWSER_PROTOCOL)),
        "Choose an appropriate protocol to be accessed by the browser. Use 'file' for Shared Folders. RemoteProtocol will always be 'file' if HTTP Home Path is empty. ",
    ),
];
static LAMBDA: &[Member] = &[enc("UserAPIKey"), m("UploadURL", Kind::Text)];
static POMF: &[Member] = &[m("UploadURL", Kind::Text), m("ResultURL", Kind::Text)];
static PLIK: &[Member] = &[
    m("URL", Kind::Text),
    enc("APIKey"),
    m("IsSecured", Kind::Bool),
    m("Login", Kind::Text),
    enc("Password"),
    m("Removable", Kind::Bool),
    m("OneShot", Kind::Bool),
    m("TTLUnit", INT),
    m("TTL", Kind::Float),
    m("HasComment", Kind::Bool),
    m("Comment", Kind::Text),
];
static KUTT: &[Member] = &[m("Host", Kind::Text), enc("APIKey"), enc("Password"), m("Reuse", Kind::Bool), m("Domain", Kind::Text)];
static IMG_FISH: &[Member] = &[enc("APIKey"), m("FileIDLength", Kind::Int { min: 8, max: 32 })];
static AMAZON_S3: &[Member] = &[
    m("AccessKeyID", Kind::Text),
    enc("SecretAccessKey"),
    m("Endpoint", Kind::Text),
    m("Region", Kind::Text),
    m("UsePathStyle", Kind::Bool),
    m("Bucket", Kind::Text),
    m("ObjectPrefix", Kind::Text),
    m("UseCustomCNAME", Kind::Bool),
    m("CustomDomain", Kind::Text),
    m("StorageClass", Kind::Choice(&S3_STORAGE_CLASS)),
    m("SetPublicACL", Kind::Bool),
    m("SignedPayload", Kind::Bool),
    m("UseMultipartUpload", Kind::Bool),
    m("MultipartConcurrency", Kind::Int { min: 1, max: 16 }),
    m("RemoveExtensionImage", Kind::Bool),
    m("RemoveExtensionVideo", Kind::Bool),
    m("RemoveExtensionText", Kind::Bool),
];

/// A class with no member the generic pages show: its page skips it.
const NO_MEMBERS: Kind = Kind::Object(&[]);

/// The properties `UploadersConfig.cs` declares, in its order.
pub static CONFIG: &[Member] = &[
    m("ImgurAccountType", Kind::Choice(&ACCOUNT_TYPE)),
    m("ImgurDirectLink", Kind::Bool),
    m("ImgurThumbnailType", Kind::Choice(&IMGUR_THUMBNAIL)),
    m("ImgurUseGIFV", Kind::Bool),
    m("ImgurOAuth2Info", Kind::Hidden),
    m("ImgurUploadSelectedAlbum", Kind::Bool),
    m("ImgurSelectedAlbum", NO_MEMBERS),
    m("ImgurAlbumList", Kind::Hidden),
    m("ImageShackSettings", Kind::Object(IMAGE_SHACK)),
    m("FlickrOAuthInfo", Kind::Hidden),
    m("FlickrSettings", Kind::Object(FLICKR)),
    m("CheveretoUploader", Kind::Object(CHEVERETO)),
    m("CheveretoDirectURL", Kind::Bool),
    enc("VgymeUserKey"),
    m("PastebinSettings", Kind::Object(PASTEBIN)),
    enc("Paste_eeUserKey"),
    m("Paste_eeEncryptPaste", Kind::Bool),
    m("GistOAuth2Info", Kind::Hidden),
    m("GistPublishPublic", Kind::Bool),
    m("GistRawURL", Kind::Bool),
    m("GistCustomURL", Kind::Text),
    enc("UpasteUserKey"),
    m("UpasteIsPublic", Kind::Bool),
    m("HastebinCustomDomain", Kind::Text),
    m("HastebinSyntaxHighlighting", Kind::Text),
    m("HastebinUseFileExtension", Kind::Bool),
    m("OneTimeSecretAPIUsername", Kind::Text),
    enc("OneTimeSecretAPIKey"),
    m("PastieIsPublic", Kind::Bool),
    m("PrivateBinSettings", Kind::Object(PRIVATEBIN)),
    m("DropboxOAuth2Info", Kind::Hidden),
    m("DropboxUploadPath", Kind::Text),
    m("DropboxAutoCreateShareableLink", Kind::Bool),
    m("DropboxUseDirectLink", Kind::Bool),
    m("FTPAccountList", Kind::List(Accounts::Ftp)),
    m("FTPSelectedImage", Kind::Selection(Accounts::Ftp)),
    m("FTPSelectedText", Kind::Selection(Accounts::Ftp)),
    m("FTPSelectedFile", Kind::Selection(Accounts::Ftp)),
    m("OneDriveV2OAuth2Info", Kind::Hidden),
    m("OneDriveV2SelectedFolder", NO_MEMBERS),
    m("OneDriveAutoCreateShareableLink", Kind::Bool),
    m("OneDriveUseDirectLink", Kind::Bool),
    m("GoogleDriveOAuth2Info", Kind::Hidden),
    m("GoogleDriveUserInfo", Kind::UserInfo),
    m("GoogleDriveIsPublic", Kind::Bool),
    m("GoogleDriveDirectLink", Kind::Bool),
    m("GoogleDriveUseFolder", Kind::Bool),
    m("GoogleDriveFolderID", Kind::Text),
    m("GoogleDriveSelectedDrive", Kind::Object(SHARED_DRIVE)),
    enc("PuushAPIKey"),
    m("SendSpaceAccountType", Kind::Choice(&ACCOUNT_TYPE)),
    m("SendSpaceUsername", Kind::Text),
    enc("SendSpacePassword"),
    m("BoxOAuth2Info", Kind::Hidden),
    m("BoxSelectedFolder", NO_MEMBERS),
    m("BoxShare", Kind::Bool),
    m("BoxShareAccessLevel", Kind::Choice(&BOX_ACCESS)),
    m("MegaEmail", Kind::Text),
    enc("MegaPassword"),
    m("MegaSessionID", Kind::Hidden),
    m("MegaMasterKey", Kind::Hidden),
    m("MegaSelectedFolder", NO_MEMBERS),
    m("LocalhostrEmail", Kind::Text),
    enc("LocalhostrPassword"),
    m("LocalhostrDirectURL", Kind::Bool),
    m("LocalhostAccountList", Kind::List(Accounts::SharedFolder)),
    m("LocalhostSelectedImages", Kind::Selection(Accounts::SharedFolder)),
    m("LocalhostSelectedText", Kind::Selection(Accounts::SharedFolder)),
    m("LocalhostSelectedFiles", Kind::Selection(Accounts::SharedFolder)),
    m("EmailSmtpServer", Kind::Text),
    m("EmailSmtpPort", INT),
    m("EmailFrom", Kind::Text),
    enc("EmailPassword"),
    m("EmailRememberLastTo", Kind::Bool),
    m("EmailLastTo", Kind::Text),
    m("EmailDefaultSubject", Kind::Text),
    m("EmailDefaultBody", Kind::Text),
    m("EmailAutomaticSend", Kind::Bool),
    m("EmailAutomaticSendTo", Kind::Text),
    m("AmazonS3Settings", Kind::Object(AMAZON_S3)),
    m("OwnCloudHost", Kind::Text),
    m("OwnCloudUsername", Kind::Text),
    enc("OwnCloudPassword"),
    m("OwnCloudPath", Kind::Text),
    m("OwnCloudExpiryTime", INT),
    m("OwnCloudCreateShare", Kind::Bool),
    m("OwnCloudDirectLink", Kind::Bool),
    m("OwnCloud81Compatibility", Kind::Bool),
    m("OwnCloudUsePreviewLinks", Kind::Bool),
    m("OwnCloudAppendFileNameToURL", Kind::Bool),
    m("OwnCloudAutoExpire", Kind::Bool),
    m("MediaFireUsername", Kind::Text),
    enc("MediaFirePassword"),
    m("MediaFirePath", Kind::Text),
    m("MediaFireUseLongLink", Kind::Bool),
    m("PushbulletSettings", NO_MEMBERS),
    m("LambdaSettings", Kind::Object(LAMBDA)),
    m("ImgFishSettings", Kind::Object(IMG_FISH)),
    m("LithiioSettings", NO_MEMBERS),
    m("PomfUploader", Kind::Object(POMF)),
    enc("SulAPIKey"),
    m("SeafileAPIURL", Kind::Text),
    enc("SeafileAuthToken"),
    m("SeafileRepoID", Kind::Text),
    m("SeafilePath", Kind::Text),
    m("SeafileIsLibraryEncrypted", Kind::Bool),
    enc("SeafileEncryptedLibraryPassword"),
    m("SeafileCreateShareableURL", Kind::Bool),
    m("SeafileCreateShareableURLRaw", Kind::Bool),
    m("SeafileShareDaysToExpire", INT),
    enc("SeafileSharePassword"),
    m("SeafileAccInfoEmail", Kind::Text),
    m("SeafileAccInfoUsage", Kind::Text),
    m("StreamableUsername", Kind::Text),
    enc("StreamablePassword"),
    m("StreamableUseDirectURL", Kind::Bool),
    m("AzureStorageAccountName", Kind::Text),
    enc("AzureStorageAccountAccessKey"),
    m("AzureStorageContainer", Kind::Text),
    m("AzureStorageEnvironment", Kind::Text),
    m("AzureStorageCustomDomain", Kind::Text),
    m("AzureStorageUploadPath", Kind::Text),
    m("AzureStorageCacheControl", Kind::Text),
    m("B2ApplicationKeyId", Kind::Text),
    enc("B2ApplicationKey"),
    m("B2BucketName", Kind::Text),
    m("B2UploadPath", Kind::Text),
    m("B2UseCustomUrl", Kind::Bool),
    m("B2CustomUrl", Kind::Text),
    m("PlikSettings", Kind::Object(PLIK)),
    m("YouTubeOAuth2Info", Kind::Hidden),
    m("YouTubeUserInfo", Kind::UserInfo),
    m("YouTubePrivacyType", Kind::Choice(&YOUTUBE_PRIVACY)),
    m("YouTubeUseShortenedLink", Kind::Bool),
    m("YouTubeShowDialog", Kind::Bool),
    m("GoogleCloudStorageOAuth2Info", Kind::Hidden),
    m("GoogleCloudStorageUserInfo", Kind::UserInfo),
    m("GoogleCloudStorageBucket", Kind::Text),
    m("GoogleCloudStorageDomain", Kind::Text),
    m("GoogleCloudStorageObjectPrefix", Kind::Text),
    m("GoogleCloudStorageRemoveExtensionImage", Kind::Bool),
    m("GoogleCloudStorageRemoveExtensionVideo", Kind::Bool),
    m("GoogleCloudStorageRemoveExtensionText", Kind::Bool),
    m("GoogleCloudStorageSetPublicACL", Kind::Bool),
    m("ImmichURL", Kind::Text),
    enc("ImmichAPIKey"),
    m("ImmichAutoCreateShareableLink", Kind::Bool),
    m("ImmichShowMetadata", Kind::Bool),
    m("BitlyOAuth2Info", Kind::Hidden),
    m("BitlyDomain", Kind::Text),
    m("YourlsAPIURL", Kind::Text),
    enc("YourlsSignature"),
    m("YourlsUsername", Kind::Text),
    enc("YourlsPassword"),
    m("PolrAPIHostname", Kind::Text),
    enc("PolrAPIKey"),
    m("PolrIsSecret", Kind::Bool),
    m("PolrUseAPIv1", Kind::Bool),
    enc("FirebaseWebAPIKey"),
    m("FirebaseDynamicLinkDomain", Kind::Text),
    m("FirebaseIsShort", Kind::Bool),
    m("KuttSettings", Kind::Object(KUTT)),
    m("ZeroWidthShortenerURL", Kind::Text),
    m("ZeroWidthShortenerToken", Kind::Text),
    m("CustomUploadersList", Kind::Hidden),
    m("CustomImageUploaderSelected", Kind::Hidden),
    m("CustomTextUploaderSelected", Kind::Hidden),
    m("CustomFileUploaderSelected", Kind::Hidden),
    m("CustomURLShortenerSelected", Kind::Hidden),
    m("CustomURLSharingServiceSelected", Kind::Hidden),
];

/// A page title: the C# literal, or a resource.
#[derive(Clone, Copy)]
pub enum Title {
    Text(&'static str),
    Resource(sharex_l10n::Key),
}

impl Title {
    pub fn text(self) -> &'static str {
        match self {
            Title::Text(text) => text,
            Title::Resource(key) => sharex_l10n::tr(key),
        }
    }
}

/// A page of the navigation (`DestinationPageDefinition`).
pub struct PageDef {
    pub id: &'static str,
    pub title: Title,
    /// The page shows the properties whose names start with one of these, ignoring case.
    pub prefixes: &'static [&'static str],
}

/// A group of the navigation (`DestinationCategoryDefinition`). Its icon is also the icon of its pages' titles.
pub struct CategoryDef {
    pub id: &'static str,
    pub title: sharex_l10n::Key,
    pub icon: &'static str,
    pub pages: &'static [PageDef],
}

macro_rules! page {
    ($id:literal, $title:literal, $($prefix:literal),+) => {
        PageDef { id: $id, title: Title::Text($title), prefixes: &[$($prefix),+] }
    };
}

/// `DestinationSettingsViewModel.Categories`.
pub static CATEGORIES: &[CategoryDef] = &[
    CategoryDef {
        id: "image-uploaders",
        title: s::DestinationSettings_Category_Image_uploaders,
        icon: i::IMAGE,
        pages: &[
            page!("imgur", "Imgur", "Imgur"),
            page!("imageshack", "ImageShack", "ImageShack"),
            page!("flickr", "Flickr", "Flickr"),
            page!("chevereto", "Chevereto", "Chevereto"),
            page!("vgyme", "vgy.me", "Vgyme"),
        ],
    },
    CategoryDef {
        id: "text-uploaders",
        title: s::DestinationSettings_Category_Text_uploaders,
        icon: i::FILE_TEXT,
        pages: &[
            page!("pastebin", "Pastebin", "Pastebin"),
            page!("paste-ee", "Paste.ee", "Paste_ee"),
            page!("gist", "GitHub Gist", "Gist"),
            page!("upaste", "uPaste", "Upaste"),
            page!("hastebin", "Hastebin", "Hastebin"),
            page!("one-time-secret", "OneTimeSecret", "OneTimeSecret"),
            page!("pastie", "Pastie", "Pastie"),
            page!("privatebin", "PrivateBin", "PrivateBin"),
        ],
    },
    CategoryDef {
        id: "file-uploaders",
        title: s::DestinationSettings_Category_File_uploaders,
        icon: i::FILE_UPLOAD,
        pages: &[
            page!("ftp", "FTP / FTPS / SFTP", "FTP"),
            page!("dropbox", "Dropbox", "Dropbox"),
            page!("onedrive", "OneDrive", "OneDrive"),
            page!("google-drive", "Google Drive", "GoogleDrive"),
            page!("puush", "puush", "Puush"),
            page!("box", "Box", "Box"),
            page!("mega", "MEGA", "Mega"),
            page!("amazon-s3", "Amazon S3", "AmazonS3"),
            page!("google-cloud-storage", "Google Cloud Storage", "GoogleCloudStorage"),
            page!("azure-storage", "Azure Storage", "AzureStorage"),
            page!("backblaze-b2", "Backblaze B2", "B2"),
            page!("owncloud", "ownCloud / Nextcloud", "OwnCloud"),
            page!("immich", "Immich", "Immich"),
            page!("mediafire", "MediaFire", "MediaFire"),
            page!("pushbullet", "Pushbullet", "Pushbullet"),
            page!("sendspace", "SendSpace", "SendSpace"),
            page!("hostr", "Hostr", "Localhostr"),
            page!("lambda", "Lambda", "Lambda"),
            page!("img-fish", "img.fish", "ImgFish"),
            page!("lobfile", "LobFile", "Lithiio"),
            page!("pomf", "Pomf", "Pomf"),
            page!("seafile", "Seafile", "Seafile"),
            page!("sul", "s-ul", "Sul"),
            page!("streamable", "Streamable", "Streamable"),
            page!("plik", "Plik", "Plik"),
            page!("youtube", "YouTube", "YouTube"),
            PageDef {
                id: "shared-folder",
                title: Title::Resource(s::DestinationSettings_Page_Shared_folder),
                prefixes: &["LocalhostAccount", "LocalhostSelected"],
            },
            page!("email", "Email", "Email"),
        ],
    },
    CategoryDef {
        id: "url-shorteners",
        title: s::DestinationSettings_Category_URL_shorteners,
        icon: i::SHORT_LINK,
        pages: &[
            page!("bitly", "bit.ly", "Bitly"),
            page!("yourls", "YOURLS", "Yourls"),
            page!("polr", "Polr", "Polr"),
            page!("firebase", "Firebase Dynamic Links", "Firebase"),
            page!("kutt", "Kutt", "Kutt"),
            page!("zero-width", "Zero Width Shortener", "ZeroWidthShortener"),
        ],
    },
];

/// The page `id` and its category.
#[cfg(test)]
pub fn page(id: &str) -> Option<(&'static CategoryDef, &'static PageDef)> {
    CATEGORIES.iter().find_map(|c| c.pages.iter().find(|p| p.id == id).map(|p| (c, p)))
}

/// Maps a `DestinationInstance::uploader` identifier to its C# page prefixes and ordered [`Member`] schema.
/// Whole-struct uploaders (`Flickr`, `Pastebin`, `PrivateBin`, `ImageShack`, `Lambda`, `Pomf`, `ImgFish`, `Plik`,
/// `Kutt`, `AmazonS3`) return their struct's own members with empty prefixes; flat-merge uploaders return their
/// `UploadersConfig` page members and prefixes.
pub fn uploader_form_schema(uploader: &str) -> (&'static [&'static str], Vec<&'static Member>) {
    let whole: Option<&'static [Member]> = match uploader {
        "AmazonS3" => Some(AMAZON_S3),
        "Flickr" => Some(FLICKR),
        "ImageShack" => Some(IMAGE_SHACK),
        "ImgFish" => Some(IMG_FISH),
        "Kutt" => Some(KUTT),
        "Lambda" => Some(LAMBDA),
        "Pastebin" => Some(PASTEBIN),
        "Plik" => Some(PLIK),
        "Pomf" => Some(POMF),
        "PrivateBin" => Some(PRIVATEBIN),
        _ => None,
    };
    if let Some(members) = whole {
        return (&[], members.iter().collect());
    }
    let page_id = match uploader {
        "Imgur" => Some("imgur"),
        "Chevereto" => Some("chevereto"),
        "Vgyme" => Some("vgyme"),
        "Paste_ee" => Some("paste-ee"),
        "Gist" => Some("gist"),
        "Upaste" => Some("upaste"),
        "Hastebin" => Some("hastebin"),
        "OneTimeSecret" => Some("one-time-secret"),
        "Pastie" => Some("pastie"),
        "Dropbox" => Some("dropbox"),
        "OneDrive" => Some("onedrive"),
        "GoogleDrive" => Some("google-drive"),
        "Puush" => Some("puush"),
        "Box" => Some("box"),
        "Mega" => Some("mega"),
        "GoogleCloudStorage" => Some("google-cloud-storage"),
        "AzureStorage" => Some("azure-storage"),
        "BackblazeB2" => Some("backblaze-b2"),
        "OwnCloud" => Some("owncloud"),
        "Immich" => Some("immich"),
        "MediaFire" => Some("mediafire"),
        "Pushbullet" => Some("pushbullet"),
        "SendSpace" => Some("sendspace"),
        "Localhostr" => Some("hostr"),
        "Lithiio" => Some("lobfile"),
        "Seafile" => Some("seafile"),
        "Sul" => Some("sul"),
        "Streamable" => Some("streamable"),
        "YouTube" => Some("youtube"),
        "Email" => Some("email"),
        "Bitly" => Some("bitly"),
        "Yourls" => Some("yourls"),
        "Polr" => Some("polr"),
        "Firebase" => Some("firebase"),
        "ZeroWidthShortener" => Some("zero-width"),
        _ => None,
    };
    let Some(id) = page_id else {
        return (&[], Vec::new());
    };
    let Some(def) = CATEGORIES.iter().flat_map(|c| c.pages.iter()).find(|p| p.id == id) else {
        return (&[], Vec::new());
    };
    (def.prefixes, page_members(def).collect())
}

/// One step of a path into the settings' JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(&'static str),
    Index(usize),
}

/// One editor of a card: its label, where its value is and what it holds.
#[derive(Clone, Debug)]
pub struct Editor {
    pub label: String,
    pub path: Vec<Step>,
    pub member: &'static Member,
}

/// One card the settings give a page, below the page's account card.
#[derive(Clone, Debug)]
pub enum Section {
    /// An account list under its title.
    List { title: String, accounts: Accounts },
    /// A titled card of editors.
    Card { title: String, editors: Vec<Editor> },
}

/// `IsAuthenticationMember`.
pub fn is_authentication(member: &Member) -> bool {
    let name = member.name.to_ascii_lowercase();
    name.contains("oauth") || name == "auth_token" || name == "userkey" || matches!(member.kind, Kind::UserInfo)
}

/// `IsSecret`: the box is masked.
pub fn is_secret(member: &Member) -> bool {
    let name = member.name.to_ascii_lowercase();
    member.encrypted
        || name.contains("password")
        || name.contains("secret")
        || name.ends_with("token")
        || name.ends_with("apikey")
        || name.ends_with("accesskey")
}

/// The properties a page leaves to its own controls (`ShouldSkipMember`). `ImgFishSettings` renders its `APIKey`
/// password box and `FileIDLength` integer editor (range `8..=32`) directly, matching C# `BuildImgFishCard`.
fn page_skips(page: &str, name: &str) -> bool {
    match page {
        "imgur" => matches!(name, "ImgurSelectedAlbum" | "ImgurAlbumList"),
        "pushbullet" => name == "PushbulletSettings",
        "puush" => name == "PuushAPIKey",
        "lobfile" => name == "LithiioSettings",
        "onedrive" => name == "OneDriveV2SelectedFolder",
        "box" => name == "BoxSelectedFolder",
        "mega" => matches!(name, "MegaEmail" | "MegaPassword" | "MegaSelectedFolder"),
        "amazon-s3" => name == "AmazonS3Settings",
        _ => false,
    }
}

/// The properties of `UploadersConfig` that page `def` takes, in declaration order.
pub fn page_members(def: &PageDef) -> impl Iterator<Item = &'static Member> {
    let prefixes = def.prefixes;
    CONFIG.iter().filter(move |member| {
        prefixes.iter().any(|p| member.name.len() >= p.len() && member.name[..p.len()].eq_ignore_ascii_case(p))
            && !matches!(member.kind, Kind::Hidden)
    })
}

/// `GetTopLevelLabel`: the property's name without the page's prefix.
pub fn top_level_label(name: &str, prefixes: &[&str]) -> String {
    if name == "LocalhostAccountList" {
        return sharex_l10n::tr(s::DestinationSettings_Accounts).into();
    }
    match unprefixed(name, prefixes) {
        "" => sharex_l10n::tr(s::DestinationSettings_Settings).into(),
        rest => format_label(rest),
    }
}

/// The property's name without the longest of the page's prefixes it starts with (ignoring case).
fn unprefixed<'a>(name: &'a str, prefixes: &[&str]) -> &'a str {
    let prefix = prefixes
        .iter()
        .filter(|p| name.len() >= p.len() && name[..p.len()].eq_ignore_ascii_case(p))
        .map(|p| p.len())
        .max();
    &name[prefix.unwrap_or(0)..]
}

/// The cards page `def` builds from the settings' properties (`BuildPage`): a card for each list and class in
/// declaration order, then one "Settings" card with the simple properties. Without any, and without an account card,
/// the window says no more settings are needed.
pub fn sections(def: &PageDef) -> Vec<Section> {
    let settings: String = sharex_l10n::tr(s::DestinationSettings_Settings).into();
    let mut cards = Vec::new();
    let mut simple = Vec::new();
    for member in page_members(def) {
        if is_authentication(member) || page_skips(def.id, member.name) {
            continue;
        }
        let label = top_level_label(member.name, def.prefixes);
        match member.kind {
            Kind::List(accounts) => cards.push(Section::List { title: label, accounts }),
            Kind::Object(members) => {
                let editors: Vec<Editor> = members
                    .iter()
                    .filter(|child| !is_authentication(child))
                    .map(|child| Editor {
                        label: format_label(child.name),
                        path: vec![Step::Key(member.name), Step::Key(child.name)],
                        member: child,
                    })
                    .collect();
                if !editors.is_empty() {
                    // By the untranslated name: `label` is in the current language.
                    let title = if matches!(unprefixed(member.name, def.prefixes), "Settings" | "Uploader") {
                        settings.clone()
                    } else {
                        label
                    };
                    cards.push(Section::Card { title, editors });
                }
            }
            _ => simple.push(Editor { label, path: vec![Step::Key(member.name)], member }),
        }
    }
    if !simple.is_empty() {
        cards.push(Section::Card { title: settings, editors: simple });
    }
    cards
}

/// The editors of account `index` of a list.
pub fn account_editors(accounts: Accounts, index: usize) -> Vec<Editor> {
    accounts
        .members()
        .iter()
        .filter(|child| !is_authentication(child))
        .map(|child| Editor {
            label: format_label(child.name),
            path: vec![Step::Key(accounts.property()), Step::Index(index), Step::Key(child.name)],
            member: child,
        })
        .collect()
}

pub(crate) use fields::{get, get_bool, get_number, get_text};
#[cfg(test)]
use fields::at_value as at;

fn json_pointer(path: &[Step]) -> String {
    let mut out = String::new();
    for step in path {
        out.push('/');
        match step {
            Step::Key(key) => out.push_str(key),
            Step::Index(index) => out.push_str(&index.to_string()),
        }
    }
    out
}

/// Writes `value` directly into the typed field at `path`, refusing wrong types and invalid paths without mutating
/// `config`. Untouched encrypted values from the loaded file stay, while the edited field's remembered pointer is
/// dropped so clearing an unreadable `$DPAPIEncrypted$` field never resurrects it.
pub fn set(config: &mut UploadersConfig, path: &[Step], value: Value) -> Result<(), String> {
    set_with(config, path, value, sharex_uploaders::sys::HAS_DPAPI)
}

fn set_with(config: &mut UploadersConfig, path: &[Step], value: Value, has_dpapi: bool) -> Result<(), String> {
    let pointer = json_pointer(path);
    let entered_protected = match &value {
        Value::String(s) if legacy::is_protected(s) => {
            if !has_dpapi || !legacy::is_encrypted_pointer(&pointer) {
                return Err("Values starting with $DPAPIEncrypted$ cannot be stored here.".into());
            }
            Some(s.clone())
        }
        _ => None,
    };
    fields::set(config, path, value)?;
    config.legacy_secrets.forget_pointer(&pointer);
    if let Some(entered) = entered_protected {
        config.legacy_secrets.mark_entered(&pointer, &entered);
    }
    Ok(())
}

/// Writes a number box's value, whole for an `int`.
pub fn set_number(config: &mut UploadersConfig, editor_kind: Kind, path: &[Step], number: f64) -> Result<(), String> {
    let value = match editor_kind {
        Kind::Float => serde_json::Number::from_f64(number).map(Value::Number).ok_or("not a finite number")?,
        Kind::Int { min, max } => Value::from((number.round() as i64).clamp(min, max)),
        _ => return Err("not a number setting".into()),
    };
    set(config, path, value)
}

/// Applies the Amazon S3 endpoint preset at `index`, setting both `Endpoint` and `Region`
/// (`DestinationSettingsPageBuilder.BuildAmazonS3Cards`).
pub fn apply_s3_endpoint(config: &mut UploadersConfig, index: usize) -> Result<(), String> {
    let endpoint = sharex_uploaders::s3::S3_ENDPOINTS
        .get(index)
        .ok_or_else(|| format!("unknown Amazon S3 endpoint index {index}"))?;
    set(config, &[Step::Key("AmazonS3Settings"), Step::Key("Endpoint")], Value::String(endpoint.endpoint.into()))?;
    set(config, &[Step::Key("AmazonS3Settings"), Step::Key("Region")], Value::String(endpoint.region.into()))
}

/// Whether an FTP account has enough settings to open the remote storage browser
/// (`UploadersConfigValidator.IsValidRemoteStorageAccount`).
pub fn is_valid_ftp_remote_storage_account(account: &sharex_uploaders::ftp::FtpAccount) -> bool {
    account.is_valid()
}

/// Whether the Remote storage browser button on `page_id` should be enabled (`DestinationSettingsPageBuilder.cs`).
pub fn remote_storage_browser_enabled(config: &UploadersConfig, page_id: &str, has_callback: bool) -> bool {
    if !has_callback {
        return false;
    }
    match page_id {
        "ftp" => config.ftp_account_list.iter().any(is_valid_ftp_remote_storage_account),
        "amazon-s3" => sharex_uploaders::s3::is_valid_s3_remote_storage(&config.amazon_s3_settings),
        _ => false,
    }
}

/// What a selection drop-down shows selected (`BetweenOrDefault`): the stored index, the first item when it is out of
/// range, none without items. The stored value is left as it is until the user picks.
pub fn selected_index(config: &UploadersConfig, accounts: Accounts, path: &[Step]) -> Option<usize> {
    let len = accounts.len(config);
    let stored = fields::get_i64(config, path).unwrap_or(0);
    (len > 0).then(|| usize::try_from(stored).ok().filter(|i| *i < len).unwrap_or(0))
}

#[cfg(test)]
#[path = "destination_pages_tests.rs"]
mod tests;
