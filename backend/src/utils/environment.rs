//! Application environment variables use the VUNORI_ prefix.
//!
//! Legacy-prefixed and unprefixed keys remain readable during the rename. The new key always
//! wins when both generations are configured.
use std::env;

pub fn var(name: &str) -> Result<String, env::VarError> {
    [
        format!("VUNORI_{name}"),
        format!("OTAMORYX_{name}"),
        name.to_string(),
    ]
    .into_iter()
    .find_map(|key| env::var(key).ok().filter(|value| !value.is_empty()))
    .ok_or(env::VarError::NotPresent)
}

pub fn var_os(name: &str) -> Option<std::ffi::OsString> {
    [
        format!("VUNORI_{name}"),
        format!("OTAMORYX_{name}"),
        name.to_string(),
    ]
    .into_iter()
    .find_map(|key| env::var_os(key).filter(|value| !value.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_prefix_has_priority_over_both_legacy_forms() {
        let key = format!("RENAME_TEST_{}", uuid::Uuid::new_v4().simple());
        let new = format!("VUNORI_{key}");
        let old_prefixed = format!("OTAMORYX_{key}");
        env::set_var(&new, "new");
        env::set_var(&old_prefixed, "legacy-prefixed");
        env::set_var(&key, "legacy");
        assert_eq!(var(&key).unwrap(), "new");
        env::remove_var(new);
        env::remove_var(old_prefixed);
        env::remove_var(key);
    }

    #[test]
    fn legacy_prefix_and_unprefixed_keys_remain_readable() {
        let key = format!("RENAME_TEST_{}", uuid::Uuid::new_v4().simple());
        let old_prefixed = format!("OTAMORYX_{key}");
        env::set_var(&old_prefixed, "legacy-prefixed");
        assert_eq!(var(&key).unwrap(), "legacy-prefixed");
        env::remove_var(old_prefixed);

        env::set_var(&key, "legacy");
        assert_eq!(var(&key).unwrap(), "legacy");
        env::remove_var(key);
    }

    #[test]
    fn empty_new_prefix_falls_back_to_the_legacy_value() {
        let key = format!("RENAME_TEST_{}", uuid::Uuid::new_v4().simple());
        let new = format!("VUNORI_{key}");
        env::set_var(&new, "");
        env::set_var(&key, "legacy");
        assert_eq!(var(&key).unwrap(), "legacy");
        env::remove_var(new);
        env::remove_var(key);
    }
}
