use std::path::PathBuf;

use vaeljs_os_core::{
    DirEnv, DirPlatform, SpecialFolder, XdgDirs, cache_dir_with, config_dir_with, data_dir_with,
    desktop_dir_with, documents_dir_with, downloads_dir_with, home_dir, home_dir_with,
    local_data_dir_with, pictures_dir_with, runtime_dir_with, special_folder, special_folder_with,
    state_dir_with, temp_dir, temp_dir_with, xdg_dirs, xdg_dirs_with,
};

#[test]
fn xdg_dirs_uses_spec_defaults_when_unset() {
    let env = DirEnv::mock(DirPlatform::Linux).with_var("HOME", "/home/alice");
    let dirs = xdg_dirs_with(&env);

    assert_eq!(
        dirs,
        XdgDirs {
            config_home: Some(PathBuf::from("/home/alice/.config")),
            data_home: Some(PathBuf::from("/home/alice/.local/share")),
            cache_home: Some(PathBuf::from("/home/alice/.cache")),
            state_home: Some(PathBuf::from("/home/alice/.local/state")),
            runtime_dir: None,
            data_dirs: vec![
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ],
            config_dirs: vec![PathBuf::from("/etc/xdg")],
        }
    );
    assert_eq!(
        config_dir_with(&env),
        Some(PathBuf::from("/home/alice/.config"))
    );
    assert_eq!(
        data_dir_with(&env),
        Some(PathBuf::from("/home/alice/.local/share"))
    );
    assert_eq!(
        local_data_dir_with(&env),
        Some(PathBuf::from("/home/alice/.local/share"))
    );
    assert_eq!(
        cache_dir_with(&env),
        Some(PathBuf::from("/home/alice/.cache"))
    );
    assert_eq!(
        state_dir_with(&env),
        Some(PathBuf::from("/home/alice/.local/state"))
    );
    assert_eq!(runtime_dir_with(&env), None);
}

#[test]
fn xdg_dirs_respects_absolute_overrides() {
    let env = DirEnv::mock(DirPlatform::Linux)
        .with_var("HOME", "/home/alice")
        .with_var("XDG_CONFIG_HOME", "/srv/cfg")
        .with_var("XDG_DATA_HOME", "/srv/data")
        .with_var("XDG_CACHE_HOME", "/srv/cache")
        .with_var("XDG_STATE_HOME", "/srv/state")
        .with_var("XDG_RUNTIME_DIR", "/run/user/1000")
        .with_var("XDG_DATA_DIRS", "/opt/share:/usr/share")
        .with_var("XDG_CONFIG_DIRS", "/etc/custom-xdg:/etc/xdg");

    let dirs = xdg_dirs_with(&env);
    assert_eq!(dirs.config_home, Some(PathBuf::from("/srv/cfg")));
    assert_eq!(dirs.data_home, Some(PathBuf::from("/srv/data")));
    assert_eq!(dirs.cache_home, Some(PathBuf::from("/srv/cache")));
    assert_eq!(dirs.state_home, Some(PathBuf::from("/srv/state")));
    assert_eq!(dirs.runtime_dir, Some(PathBuf::from("/run/user/1000")));
    assert_eq!(
        dirs.data_dirs,
        vec![PathBuf::from("/opt/share"), PathBuf::from("/usr/share")]
    );
    assert_eq!(
        dirs.config_dirs,
        vec![PathBuf::from("/etc/custom-xdg"), PathBuf::from("/etc/xdg")]
    );
}

#[test]
fn xdg_dirs_ignores_relative_paths_per_spec() {
    let env = DirEnv::mock(DirPlatform::Linux)
        .with_var("HOME", "/home/alice")
        .with_var("XDG_CONFIG_HOME", "relative/config")
        .with_var("XDG_DATA_HOME", "./local/share")
        .with_var("XDG_CACHE_HOME", "../cache")
        .with_var("XDG_STATE_HOME", "")
        .with_var("XDG_RUNTIME_DIR", "run/user/1000")
        .with_var("XDG_DATA_DIRS", "rel/share:/opt/share::another/rel")
        .with_var("XDG_CONFIG_DIRS", "rel/cfg:also/rel");

    let dirs = xdg_dirs_with(&env);
    assert_eq!(dirs.config_home, Some(PathBuf::from("/home/alice/.config")));
    assert_eq!(
        dirs.data_home,
        Some(PathBuf::from("/home/alice/.local/share"))
    );
    assert_eq!(dirs.cache_home, Some(PathBuf::from("/home/alice/.cache")));
    assert_eq!(
        dirs.state_home,
        Some(PathBuf::from("/home/alice/.local/state"))
    );
    assert_eq!(dirs.runtime_dir, None);
    assert_eq!(dirs.data_dirs, vec![PathBuf::from("/opt/share")]);
    assert_eq!(dirs.config_dirs, vec![PathBuf::from("/etc/xdg")]);
}

#[test]
fn linux_user_dirs_and_special_folders() {
    let user_dirs = r#"
# Custom XDG user dirs
XDG_DESKTOP_DIR="$HOME/MyDesktop"
XDG_DOCUMENTS_DIR="${HOME}/Docs"
XDG_DOWNLOAD_DIR="/mnt/downloads"
XDG_PICTURES_DIR="relative/ignored"
"#;
    let env = DirEnv::mock(DirPlatform::Linux)
        .with_var("HOME", "/home/alice")
        .with_var("XDG_DATA_HOME", "/home/alice/.data")
        .with_var("XDG_PICTURES_DIR", "/mnt/pics")
        .with_var("TMPDIR", "/var/tmp/alice")
        .with_user_dirs_config(user_dirs);

    assert_eq!(
        desktop_dir_with(&env),
        Some(PathBuf::from("/home/alice/MyDesktop"))
    );
    assert_eq!(
        documents_dir_with(&env),
        Some(PathBuf::from("/home/alice/Docs"))
    );
    assert_eq!(
        downloads_dir_with(&env),
        Some(PathBuf::from("/mnt/downloads"))
    );
    assert_eq!(pictures_dir_with(&env), Some(PathBuf::from("/mnt/pics")));
    assert_eq!(temp_dir_with(&env), PathBuf::from("/var/tmp/alice"));

    assert_eq!(
        special_folder_with(SpecialFolder::UserProfile, &env),
        Some(PathBuf::from("/home/alice"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ApplicationData, &env),
        Some(PathBuf::from("/home/alice/.config"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::LocalApplicationData, &env),
        Some(PathBuf::from("/home/alice/.data"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::CommonApplicationData, &env),
        Some(PathBuf::from("/usr/share"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyDocuments, &env),
        Some(PathBuf::from("/home/alice/Docs"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Personal, &env),
        Some(PathBuf::from("/home/alice/Docs"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyMusic, &env),
        Some(PathBuf::from("/home/alice/Music"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyVideos, &env),
        Some(PathBuf::from("/home/alice/Videos"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Templates, &env),
        Some(PathBuf::from("/home/alice/Templates"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Fonts, &env),
        Some(PathBuf::from("/home/alice/.data/fonts"))
    );
    assert_eq!(special_folder_with(SpecialFolder::ProgramFiles, &env), None);
    assert_eq!(
        special_folder_with(SpecialFolder::ProgramFilesX86, &env),
        None
    );
    assert_eq!(special_folder_with(SpecialFolder::System, &env), None);
    assert_eq!(special_folder_with(SpecialFolder::Windows, &env), None);
    assert_eq!(
        special_folder_with(SpecialFolder::Temp, &env),
        Some(PathBuf::from("/var/tmp/alice"))
    );
}

#[test]
fn macos_dirs_and_special_folders() {
    let env = DirEnv::mock(DirPlatform::MacOs).with_var("HOME", "/Users/alice");

    assert_eq!(home_dir_with(&env), Some(PathBuf::from("/Users/alice")));
    assert_eq!(
        config_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Library/Application Support"))
    );
    assert_eq!(
        data_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Library/Application Support"))
    );
    assert_eq!(
        local_data_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Library/Application Support"))
    );
    assert_eq!(
        cache_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Library/Caches"))
    );
    assert_eq!(state_dir_with(&env), None);
    assert_eq!(runtime_dir_with(&env), None);
    assert_eq!(
        desktop_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Desktop"))
    );
    assert_eq!(
        documents_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Documents"))
    );
    assert_eq!(
        downloads_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Downloads"))
    );
    assert_eq!(
        pictures_dir_with(&env),
        Some(PathBuf::from("/Users/alice/Pictures"))
    );

    assert_eq!(
        special_folder_with(SpecialFolder::CommonApplicationData, &env),
        Some(PathBuf::from("/Library/Application Support"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyVideos, &env),
        Some(PathBuf::from("/Users/alice/Movies"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Fonts, &env),
        Some(PathBuf::from("/Users/alice/Library/Fonts"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ProgramFiles, &env),
        Some(PathBuf::from("/Applications"))
    );
    assert_eq!(special_folder_with(SpecialFolder::Templates, &env), None);
    assert_eq!(
        special_folder_with(SpecialFolder::ProgramFilesX86, &env),
        None
    );
    assert_eq!(special_folder_with(SpecialFolder::System, &env), None);
    assert_eq!(special_folder_with(SpecialFolder::Windows, &env), None);
}

fn windows_mock_env() -> DirEnv {
    DirEnv::mock(DirPlatform::Windows)
        .with_var("USERPROFILE", r"C:\Users\alice")
        .with_var("APPDATA", r"C:\Users\alice\AppData\Roaming")
        .with_var("LOCALAPPDATA", r"C:\Users\alice\AppData\Local")
        .with_var("ProgramData", r"C:\ProgramData")
        .with_var("ProgramFiles", r"C:\Program Files")
        .with_var("ProgramFiles(x86)", r"C:\Program Files (x86)")
        .with_var("SystemRoot", r"C:\Windows")
        .with_var("TEMP", r"C:\Users\alice\AppData\Local\Temp")
}

#[test]
fn windows_standard_dirs() {
    let env = windows_mock_env();

    assert_eq!(home_dir_with(&env), Some(PathBuf::from(r"C:\Users\alice")));
    assert_eq!(
        config_dir_with(&env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Roaming"))
    );
    assert_eq!(
        data_dir_with(&env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Roaming"))
    );
    assert_eq!(
        local_data_dir_with(&env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Local"))
    );
    assert_eq!(
        cache_dir_with(&env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Local"))
    );
    assert_eq!(state_dir_with(&env), None);
    assert_eq!(runtime_dir_with(&env), None);
}

#[test]
fn windows_special_folders() {
    let env = windows_mock_env();

    assert_eq!(
        special_folder_with(SpecialFolder::UserProfile, &env),
        Some(PathBuf::from(r"C:\Users\alice"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ApplicationData, &env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Roaming"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::LocalApplicationData, &env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Local"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::CommonApplicationData, &env),
        Some(PathBuf::from(r"C:\ProgramData"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Desktop, &env),
        Some(PathBuf::from(r"C:\Users\alice\Desktop"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyDocuments, &env),
        Some(PathBuf::from(r"C:\Users\alice\Documents"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Personal, &env),
        Some(PathBuf::from(r"C:\Users\alice\Documents"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Downloads, &env),
        Some(PathBuf::from(r"C:\Users\alice\Downloads"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyPictures, &env),
        Some(PathBuf::from(r"C:\Users\alice\Pictures"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyMusic, &env),
        Some(PathBuf::from(r"C:\Users\alice\Music"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::MyVideos, &env),
        Some(PathBuf::from(r"C:\Users\alice\Videos"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Templates, &env),
        Some(PathBuf::from(
            r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Templates"
        ))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Fonts, &env),
        Some(PathBuf::from(r"C:\Windows\Fonts"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ProgramFiles, &env),
        Some(PathBuf::from(r"C:\Program Files"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ProgramFilesX86, &env),
        Some(PathBuf::from(r"C:\Program Files (x86)"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::System, &env),
        Some(PathBuf::from(r"C:\Windows\System32"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Windows, &env),
        Some(PathBuf::from(r"C:\Windows"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::Temp, &env),
        Some(PathBuf::from(r"C:\Users\alice\AppData\Local\Temp"))
    );
}

#[test]
fn windows_homedrive_fallback() {
    let homedrive_env = DirEnv::mock(DirPlatform::Windows)
        .with_var("HOMEDRIVE", "D:")
        .with_var("HOMEPATH", r"\Users\bob");
    assert_eq!(
        home_dir_with(&homedrive_env),
        Some(PathBuf::from(r"D:\Users\bob"))
    );
    assert_eq!(
        special_folder_with(SpecialFolder::ApplicationData, &homedrive_env),
        Some(PathBuf::from(r"D:\Users\bob\AppData\Roaming"))
    );
}

#[test]
fn special_folder_parse_supports_all_variants() {
    let all = [
        ("UserProfile", SpecialFolder::UserProfile),
        ("ApplicationData", SpecialFolder::ApplicationData),
        ("LocalApplicationData", SpecialFolder::LocalApplicationData),
        (
            "CommonApplicationData",
            SpecialFolder::CommonApplicationData,
        ),
        ("Desktop", SpecialFolder::Desktop),
        ("MyDocuments", SpecialFolder::MyDocuments),
        ("Personal", SpecialFolder::Personal),
        ("Downloads", SpecialFolder::Downloads),
        ("MyPictures", SpecialFolder::MyPictures),
        ("MyMusic", SpecialFolder::MyMusic),
        ("MyVideos", SpecialFolder::MyVideos),
        ("Templates", SpecialFolder::Templates),
        ("Fonts", SpecialFolder::Fonts),
        ("ProgramFiles", SpecialFolder::ProgramFiles),
        ("ProgramFilesX86", SpecialFolder::ProgramFilesX86),
        ("System", SpecialFolder::System),
        ("Windows", SpecialFolder::Windows),
        ("Temp", SpecialFolder::Temp),
    ];

    for (name, expected) in all {
        assert_eq!(SpecialFolder::parse(name), Some(expected));
        assert_eq!(expected.as_str(), name);
        assert_eq!(expected.to_string(), name);
    }

    assert_eq!(
        SpecialFolder::parse("application-data"),
        Some(SpecialFolder::ApplicationData)
    );
    assert_eq!(
        SpecialFolder::parse("local_application_data"),
        Some(SpecialFolder::LocalApplicationData)
    );
    assert_eq!(
        SpecialFolder::parse("userProfile"),
        Some(SpecialFolder::UserProfile)
    );
    assert_eq!(SpecialFolder::parse("nonexistent"), None);
}

#[test]
fn live_host_dirs_smoke_check() {
    let tmp = temp_dir();
    assert!(!tmp.as_os_str().is_empty());
    assert_eq!(special_folder(SpecialFolder::Temp), Some(tmp));

    let xdg = xdg_dirs();
    if let Some(home) = home_dir() {
        assert!(home.is_absolute());
        assert_eq!(special_folder(SpecialFolder::UserProfile), Some(home));
        assert!(xdg.config_home.is_some());
    }
}
