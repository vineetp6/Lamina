//! Document colour settings (Req 53): working space, proof profile, rendering intent and black
//! point compensation, stored in `DocumentModel::color`.
//!
//! The command checks names only. It does not read a proof profile file; the app layer loads
//! it when it builds the soft proof, so a missing file never blocks an edit.

use lamina_color::{Profile, WorkingSpace};
use lamina_scene::{ColorSettings, DocumentModel};

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

/// Replaces the document's colour settings. Undo restores the previous ones.
pub struct SetColorSettings {
    pub settings: ColorSettings,
    old: Option<ColorSettings>,
}

impl SetColorSettings {
    pub fn new(settings: ColorSettings) -> Self {
        Self { settings, old: None }
    }

    /// Checks the settings without applying them.
    pub fn validate(settings: &ColorSettings) -> Result<()> {
        let invalid = |m: String| Err(CommandError::Invalid(m));
        if WorkingSpace::parse(&settings.working_space).is_none() {
            return invalid(format!("unknown working space {:?}; use sRGB, Display P3 or CMYK", settings.working_space));
        }
        match settings.proof_profile.as_deref() {
            None => {}
            Some(p) if p.trim().is_empty() => return invalid("the proof profile name is empty".into()),
            Some(p) if p.starts_with("builtin:") && Profile::builtin(p).is_none() => {
                return invalid(format!("unknown built-in proof profile {p:?}"));
            }
            Some(_) => {}
        }
        Ok(())
    }
}

impl ModelCommand for SetColorSettings {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        Self::validate(&self.settings)?;
        self.old = Some(std::mem::replace(&mut m.color, self.settings.clone()));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        m.color = old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::RenderingIntent;

    fn settings() -> ColorSettings {
        ColorSettings {
            working_space: "Display P3".into(),
            proof_profile: Some("builtin:generic-cmyk".into()),
            intent: RenderingIntent::RelativeColorimetric,
            black_point_compensation: true,
        }
    }

    #[test]
    fn apply_and_revert_restore_the_previous_settings() {
        let mut m = DocumentModel::new();
        let before = m.color.clone();
        let mut c = SetColorSettings::new(settings());
        c.apply(&mut m).unwrap();
        assert_eq!(m.color, settings());
        c.revert(&mut m).unwrap();
        assert_eq!(m.color, before);
        c.apply(&mut m).unwrap();
        assert_eq!(m.color, settings());
    }

    #[test]
    fn bad_names_are_rejected_and_leave_the_model_unchanged() {
        let mut m = DocumentModel::new();
        let before = m.color.clone();
        for s in [
            ColorSettings { working_space: "Adobe RGB".into(), ..settings() },
            ColorSettings { proof_profile: Some("builtin:nope".into()), ..settings() },
            ColorSettings { proof_profile: Some("  ".into()), ..settings() },
        ] {
            assert!(SetColorSettings::new(s).apply(&mut m).is_err());
            assert_eq!(m.color, before);
        }
        assert!(SetColorSettings::new(settings()).revert(&mut m).is_err());
        // A file path is accepted without being read.
        let file = ColorSettings { proof_profile: Some("C:/profiles/press.icc".into()), ..settings() };
        assert!(SetColorSettings::new(file).apply(&mut m).is_ok());
    }
}
