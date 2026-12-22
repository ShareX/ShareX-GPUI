//! `UploadResult`.

use crate::http::ResponseInfo;

#[derive(Clone, Debug)]
pub struct UploadResult {
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub shortened_url: String,
    pub response: String,
    pub response_info: Option<ResponseInfo>,
    pub is_success: bool,
    /// An uploader may succeed without giving a URL (`{output:...}` custom uploaders).
    pub is_url_expected: bool,
    pub errors: Vec<String>,
    /// The title of the errors (`UploaderErrorInfo.Title`, from `UploaderErrorManager.DefaultTitle`): "{0} error" with
    /// the uploader's name. Kept beside the errors, so `errors_text` is `ErrorsToString`, which joins only the texts.
    pub error_title: String,
    /// A built-in account's token the upload refreshed, for the caller to store and save (#1799). Only the built-in
    /// uploaders set it; a destination instance stores its own token in the secret store before the upload.
    pub refreshed_oauth: Option<crate::oauth::RefreshedOAuth>,
}

impl Default for UploadResult {
    fn default() -> Self {
        Self {
            url: String::new(),
            thumbnail_url: String::new(),
            deletion_url: String::new(),
            shortened_url: String::new(),
            response: String::new(),
            response_info: None,
            is_success: false,
            is_url_expected: true,
            errors: Vec::new(),
            error_title: String::new(),
            refreshed_oauth: None,
        }
    }
}

impl UploadResult {
    pub fn error(message: impl Into<String>) -> Self {
        Self { errors: vec![message.into()], ..Default::default() }
    }

    /// `IsError`: there are errors and (when a URL is expected) no URL.
    pub fn is_error(&self) -> bool {
        !self.errors.is_empty() && (!self.is_url_expected || self.url.is_empty())
    }

    /// The URL to use: the shortened URL, otherwise the URL (`ToString`).
    pub fn best_url(&self) -> &str {
        if !self.shortened_url.is_empty() { &self.shortened_url } else { &self.url }
    }

    /// Keeps a response's text as `Response` only when its status is 2xx. C#'s `SendRequestAsync` and
    /// `SendRequestFileAsync` give `null` for a non-2xx status (the text goes into the error report instead), so a
    /// failed upload has no "Show response..." entry in the task menu. Imgur sets `ReturnResponseOnError` and keeps
    /// the text itself.
    pub fn set_response(&mut self, response: &ResponseInfo) {
        self.response = if response.is_success() { response.text.clone() } else { String::new() };
    }

    /// Keeps `response` as the result's response text ([`Self::set_response`]) and response info, and returns whether
    /// its status was a success.
    pub fn record_response(&mut self, response: ResponseInfo) -> bool {
        self.set_response(&response);
        let ok = response.is_success();
        self.response_info = Some(response);
        ok
    }

    pub fn errors_text(&self) -> String {
        self.errors.join("\n\n")
    }

    /// `ForceHTTPS`.
    pub fn force_https(&mut self) {
        for u in [&mut self.url, &mut self.thumbnail_url, &mut self.deletion_url, &mut self.shortened_url] {
            if !u.is_empty() {
                *u = format!("https://{}", crate::url::remove_prefix(u));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_replaces_a_scheme_in_capitals() {
        let mut result = UploadResult { url: "HTTP://host/x".into(), ..Default::default() };
        result.force_https();
        assert_eq!(result.url, "https://host/x");
    }

    #[test]
    fn set_response_keeps_only_2xx_text() {
        let mut r = UploadResult::default();
        r.set_response(&ResponseInfo { status: 200, text: "ok".into(), ..Default::default() });
        assert_eq!(r.response, "ok");
        r.set_response(&ResponseInfo { status: 500, text: "Internal error".into(), ..Default::default() });
        assert_eq!(r.response, "");
        r.set_response(&ResponseInfo { status: 404, text: "missing".into(), ..Default::default() });
        assert_eq!(r.response, "");
    }
}
