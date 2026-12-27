//! Keep the old app's native preferences. Old archives stay where they are.

#![cfg(target_os = "macos")]

use objc2_foundation::{NSString, NSUserDefaults};

pub fn migrate(bundled: bool) {
    if bundled
        && develop_settings::presets::user_data_dir_override().is_none()
        && crate::catalogs::lock::inherited_value().is_none()
    {
        migrate_native_preferences(
            &NSUserDefaults::standardUserDefaults(),
            &NSString::from_str("io.github.tkjaer.photo-workflow-lab"),
            &NSString::from_str("io.github.lysarkiv.lysarkiv"),
        );
    }
}

fn migrate_native_preferences(defaults: &NSUserDefaults, old: &NSString, new: &NSString) {
    if defaults.persistentDomainForName(new).is_none()
        && let Some(domain) = defaults.persistentDomainForName(old)
    {
        // SAFETY: `domain` came from UserDefaults, so all values are valid
        // preference property-list objects.
        unsafe { defaults.setPersistentDomain_forName(&domain, new) };
        if !defaults.synchronize() {
            eprintln!("lysarkiv: could not save the migrated macOS preferences");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSDictionary;

    #[test]
    fn macos_preferences_are_copied_without_overwriting_an_existing_domain() {
        let temp = tempfile::tempdir().unwrap();
        let suffix = temp.path().file_name().unwrap().to_string_lossy();
        let old = NSString::from_str(&format!("io.github.lysarkiv.test.old.{suffix}"));
        let new = NSString::from_str(&format!("io.github.lysarkiv.test.new.{suffix}"));
        let defaults = NSUserDefaults::standardUserDefaults();
        migrate_native_preferences(&defaults, &old, &new);
        let absent = defaults.persistentDomainForName(&new).is_none();

        let key = NSString::from_str("theme");
        let dark = NSString::from_str("dark");
        let light = NSString::from_str("light");
        let old_values = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[&dark]);
        let new_values = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[&light]);
        // SAFETY: Both dictionaries contain only preference property-list strings.
        unsafe { defaults.setPersistentDomain_forName(&old_values, &old) };
        migrate_native_preferences(&defaults, &old, &new);
        let copied = defaults.persistentDomainForName(&new);
        // SAFETY: The values have the same property-list types as above.
        unsafe { defaults.setPersistentDomain_forName(&new_values, &new) };
        migrate_native_preferences(&defaults, &old, &new);
        let preserved = defaults.persistentDomainForName(&new);
        let source = defaults.persistentDomainForName(&old);
        defaults.removePersistentDomainForName(&old);
        defaults.removePersistentDomainForName(&new);

        assert!(absent);
        assert!(copied.is_some_and(|values| values.isEqualToDictionary(&old_values)));
        assert!(preserved.is_some_and(|values| values.isEqualToDictionary(&new_values)));
        assert!(source.is_some_and(|values| values.isEqualToDictionary(&old_values)));
    }
}
