// SPDX-License-Identifier: Apache-2.0

//! Which picture a caption of the Document fold belongs to.

use super::{Adjacent, DocumentFold, reference};

impl DocumentFold {
    /// A caption item just created: the picture right before it takes it,
    /// otherwise it waits for the picture right after it.
    ///
    /// A role says more than adjacency does: a `subfigure` caption stands
    /// before its picture and never belongs to the one before it, and a
    /// caption with another role names a float that shows no picture here.
    pub(super) fn bind_caption(&mut self, caption_ref: String, role: &str) {
        if !role.is_empty() {
            self.adjacent = if role == "subfigure" {
                Adjacent::Caption(caption_ref)
            } else {
                Adjacent::Nothing
            };
            return;
        }
        match std::mem::take(&mut self.adjacent) {
            Adjacent::Picture(picture_ref) => {
                if let Some(picture) = self.picture_at(&picture_ref) {
                    picture.captions.push(reference(&caption_ref));
                }
                // One caption per picture from adjacency: a second caption
                // block belongs to whatever comes next, not to the same
                // picture twice.
            }
            Adjacent::Nothing | Adjacent::Caption(_) => {
                self.adjacent = Adjacent::Caption(caption_ref);
            }
        }
    }
}
