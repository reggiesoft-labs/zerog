use std::path::Path;

const LED_DIRECTORY: &str = "/sys/class/leds";

pub(crate) fn keyboard_light() -> Option<bool> {
    light_in(Path::new(LED_DIRECTORY))
}

fn light_in(directory: &Path) -> Option<bool> {
    std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with("::capslock"))
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("brightness")).ok())
        .filter_map(|brightness| brightness.trim().parse::<u32>().ok())
        .map(|brightness| brightness > 0)
        .reduce(|left, right| left || right)
}

#[cfg(test)]
mod tests {
    use super::light_in;

    #[test]
    fn caps_lock_is_on_when_any_keyboard_light_is_on() {
        let folder = tempfile::tempdir().unwrap();
        let set_light = |name: &str, brightness: &str| {
            let light = folder.path().join(name);
            std::fs::create_dir_all(&light).unwrap();
            std::fs::write(light.join("brightness"), brightness).unwrap();
        };
        assert_eq!(light_in(folder.path()), None);
        set_light("input3::numlock", "1\n");
        assert_eq!(light_in(folder.path()), None);
        set_light("input3::capslock", "0\n");
        assert_eq!(light_in(folder.path()), Some(false));
        set_light("input9::capslock", "1\n");
        assert_eq!(light_in(folder.path()), Some(true));
    }
}
