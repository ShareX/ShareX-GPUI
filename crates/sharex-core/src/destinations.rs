//! Upload destinations (`ShareX.UploadersLib/Enums.cs`): enum names as stored in the task settings, with their
//! display names (`[Description]`, or localized for the `// Localized` ones).

/// A destination enum: its C# type name and its values with fixed display names (`None` = localized).
pub struct DestinationList {
    pub type_name: &'static str,
    pub values: &'static [(&'static str, Option<&'static str>)],
}

impl DestinationList {
    /// The display name of `value` (`GetLocalizedDescription`). A value this version does not have (or no longer has,
    /// as Photobucket) is named as it is, as the upload names it, not as the list's first entry.
    pub fn describe<'a>(&self, value: &'a str) -> &'a str {
        let Some((name, fallback)) = self.values.iter().find(|(n, _)| *n == value).map(|(n, d)| (*n, d.unwrap_or(n))) else {
            return value;
        };
        sharex_l10n::tr_name(
            sharex_l10n::uploaders::CATALOG,
            &format!("{}_{name}", self.type_name),
        )
        .unwrap_or(fallback)
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.values.iter().map(|(n, _)| *n)
    }
}

pub const IMAGE_DESTINATIONS: DestinationList = DestinationList {
    type_name: "ImageDestination",
    values: &[
        ("Imgur", Some("Imgur")),
        ("ImageShack", Some("ImageShack")),
        ("Flickr", Some("Flickr")),
        ("Chevereto", Some("Chevereto")),
        ("Vgyme", Some("vgy.me")),
        ("CustomImageUploader", None),
        ("FileUploader", None),
    ],
};

pub const TEXT_DESTINATIONS: DestinationList = DestinationList {
    type_name: "TextDestination",
    values: &[
        ("Pastebin", Some("Pastebin")),
        ("Paste2", Some("Paste2")),
        ("Slexy", Some("Slexy")),
        ("Paste_ee", Some("Paste.ee")),
        ("Gist", Some("GitHub Gist")),
        ("Upaste", Some("uPaste")),
        ("Hastebin", Some("Hastebin")),
        ("OneTimeSecret", Some("OneTimeSecret")),
        ("Pastie", Some("Pastie")),
        ("PrivateBin", Some("PrivateBin")),
        ("CustomTextUploader", None),
        ("FileUploader", None),
    ],
};

pub const FILE_DESTINATIONS: DestinationList = DestinationList {
    type_name: "FileDestination",
    values: &[
        ("Dropbox", Some("Dropbox")),
        ("FTP", Some("FTP")),
        ("OneDrive", Some("OneDrive")),
        ("GoogleDrive", Some("Google Drive")),
        ("Puush", Some("puush")),
        ("Box", Some("Box")),
        ("Mega", Some("MEGA")),
        ("AmazonS3", Some("Amazon S3")),
        ("GoogleCloudStorage", Some("Google Cloud Storage")),
        ("AzureStorage", Some("Azure Storage")),
        ("BackblazeB2", Some("Backblaze B2")),
        ("OwnCloud", Some("ownCloud / Nextcloud")),
        ("Immich", Some("Immich")),
        ("MediaFire", Some("MediaFire")),
        ("Pushbullet", Some("Pushbullet")),
        ("SendSpace", Some("SendSpace")),
        ("Localhostr", Some("Hostr")),
        ("Lambda", Some("Lambda")),
        ("ImgFish", Some("img.fish")),
        ("Pomf", Some("Pomf")),
        ("Uguu", Some("Uguu")),
        ("Seafile", Some("Seafile")),
        ("Streamable", Some("Streamable")),
        ("Sul", Some("s-ul")),
        ("Lithiio", Some("LobFile")),
        ("Transfersh", Some("transfer.sh")),
        ("Plik", Some("Plik")),
        ("YouTube", Some("YouTube")),
        ("SharedFolder", None),
        ("Email", None),
        ("CustomFileUploader", None),
    ],
};

pub const URL_SHORTENERS: DestinationList = DestinationList {
    type_name: "UrlShortenerType",
    values: &[
        ("BITLY", Some("bit.ly")),
        ("ISGD", Some("is.gd")),
        ("VGD", Some("v.gd")),
        ("TINYURL", Some("tinyurl.com")),
        ("TURL", Some("turl.ca")),
        ("YOURLS", Some("yourls.org")),
        ("QRnet", Some("qr.net")),
        ("VURL", Some("vurl.com")),
        ("TwoGP", Some("2.gp")),
        ("Polr", Some("Polr")),
        ("FirebaseDynamicLinks", Some("Firebase Dynamic Links")),
        ("Kutt", Some("Kutt")),
        ("ZeroWidthShortener", Some("Zero Width Shortener")),
        ("CustomURLShortener", None),
    ],
};

pub const URL_SHARING_SERVICES: DestinationList = DestinationList {
    type_name: "URLSharingServices",
    values: &[
        ("Email", None),
        ("Facebook", Some("Facebook")),
        ("Reddit", Some("Reddit")),
        ("Pinterest", Some("Pinterest")),
        ("Tumblr", Some("Tumblr")),
        ("LinkedIn", Some("LinkedIn")),
        ("StumbleUpon", Some("StumbleUpon")),
        ("Delicious", Some("Delicious")),
        ("VK", Some("VK")),
        ("Pushbullet", Some("Pushbullet")),
        ("GoogleImageSearch", None),
        ("BingVisualSearch", None),
        ("CustomURLSharingService", None),
    ],
};
