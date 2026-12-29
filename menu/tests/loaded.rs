//! The menu as Windows uses it: loaded from its file, asked through its interfaces, with real files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic, non_snake_case)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Instant;
use std::{env, fs};

use converthing_menu::{MENU, PASTE_MENU};
use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::IObjectWithSite;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ECF_HASSUBCOMMANDS, ECF_SEPARATORBEFORE, ECS_ENABLED, ECS_HIDDEN, IExplorerCommand, ILCreateFromPathW, ILFree,
    IShellItemArray, SHCreateShellItemArrayFromIDLists,
};
use windows_core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PWSTR, s};

type GetClass = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;

fn marked(files: &[PathBuf]) -> IShellItemArray {
    unsafe {
        let lists: Vec<*const ITEMIDLIST> =
            files.iter().map(|file| ILCreateFromPathW(&HSTRING::from(file.as_path())).cast_const()).collect();
        assert!(lists.iter().all(|list| !list.is_null()));
        let array = SHCreateShellItemArrayFromIDLists(&lists).unwrap();
        lists.iter().for_each(|&list| ILFree(Some(list)));
        array
    }
}

fn text(given: PWSTR) -> String {
    unsafe {
        let text = given.to_string().unwrap();
        CoTaskMemFree(Some(given.0.cast()));
        text
    }
}

fn inside(menu: &IExplorerCommand) -> Vec<IExplorerCommand> {
    let row = unsafe { menu.EnumSubCommands().unwrap() };
    let mut all = Vec::new();
    loop {
        let mut place = [const { None }; 2];
        let mut fetched = 0;
        let answer = unsafe { row.Next(&mut place, Some(&mut fetched)) };
        all.extend(place.into_iter().flatten());
        if answer == S_FALSE {
            return all;
        }
        assert_eq!((answer, fetched), (S_OK, 2));
    }
}

fn folder(name: &str) -> PathBuf {
    let folder = env::temp_dir().join(format!("converthing-{name}-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// The program that takes the place of the converter and writes down its words, so that nothing is converted here.
fn stand_in(beside: &Path) -> PathBuf {
    let source = beside.join("stand_in.rs");
    fs::write(
        &source,
        r#"fn main() {
        let words: Vec<String> = std::env::args().skip(1).collect();
        let list = std::fs::read_to_string(words.last().unwrap()).unwrap();
        std::fs::remove_file(words.last().unwrap()).unwrap();
        let told = std::env::current_exe().unwrap().with_file_name("told");
        std::fs::write(&told, format!("{}|{list}", words[..words.len() - 1].join(" "))).unwrap();
        std::fs::rename(&told, told.with_extension("txt")).unwrap();
    }"#,
    )
    .unwrap();
    let done = std::process::Command::new("rustc").arg(&source).arg("-o").arg(beside.join("converthing.exe")).status().unwrap();
    assert!(done.success());
    beside.join("told.txt")
}

#[test]
fn the_menu_works_as_windows_asks_it() {
    let folder = folder("menu");
    let library = folder.join("converthing_menu.dll");
    let built = env::current_exe().unwrap().with_file_name("converthing_menu.dll");
    fs::copy(built, &library).unwrap();
    let told = stand_in(&folder);
    let make = |names: &[&str]| {
        names.iter().map(|name| folder.join(name)).inspect(|path| fs::write(path, "x").unwrap()).collect::<Vec<_>>()
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
        let module = LoadLibraryW(&HSTRING::from(library.as_path())).unwrap();
        let get: GetClass = std::mem::transmute(GetProcAddress(module, s!("DllGetClassObject")).unwrap());
        let can_unload: CanUnload = std::mem::transmute(GetProcAddress(module, s!("DllCanUnloadNow")).unwrap());
        assert_eq!(can_unload(), S_OK);
        let mut maker = std::ptr::null_mut();
        assert!(get(&GUID::from_u128(1), &IClassFactory::IID, &mut maker).is_err() && maker.is_null());
        get(&MENU, &IClassFactory::IID, &mut maker).unwrap();
        let maker = IClassFactory::from_raw(maker);
        let menu: IExplorerCommand = maker.CreateInstance(None).unwrap();
        assert_eq!(can_unload(), S_FALSE);

        // Its state is not asked for here: it looks at what is really copied on this computer.
        let mut other = std::ptr::null_mut();
        get(&PASTE_MENU, &IClassFactory::IID, &mut other).unwrap();
        let paste: IExplorerCommand = IClassFactory::from_raw(other).CreateInstance(None).unwrap();
        assert_eq!(text(paste.GetTitle(None).unwrap()), "Converthing");
        let sited: IObjectWithSite = paste.cast().unwrap();
        assert!(sited.GetSite::<IUnknown>().is_err() && paste.EnumSubCommands().is_err());
        sited.SetSite(&menu).unwrap();
        assert_eq!(sited.GetSite::<IExplorerCommand>().unwrap(), menu);
        sited.SetSite(None).unwrap();
        drop((paste, sited));

        let photos = make(&["one.heic", "İki & ığüş 照片, 3.HEIC"]);
        let items = marked(&photos);
        assert_eq!(text(menu.GetTitle(&items).unwrap()), "Converthing");
        assert_eq!(text(menu.GetIcon(&items).unwrap()), format!("{},0", folder.join("converthing.exe").display()));
        assert_eq!(menu.GetFlags().unwrap(), ECF_HASSUBCOMMANDS.0 as u32);
        assert_eq!(menu.GetState(&items, false).unwrap(), ECS_ENABLED.0 as u32);
        let entries = inside(&menu);
        let titles: Vec<_> = entries.iter().map(|entry| text(entry.GetTitle(&items).unwrap())).collect();
        assert_eq!(titles[..4], ["JPG", "PNG", "PDF", "WebP"]);
        assert_eq!(titles.len(), 7, "{titles:?}");
        let has_line = |place: usize| entries[place].GetFlags().unwrap() == ECF_SEPARATORBEFORE.0 as u32;
        assert_eq!((0..7).map(has_line).collect::<Vec<_>>(), [false, false, false, false, true, true, false]);

        for (place, words) in [(0, "--to jpg --list"), (4, "--under 25MB --list"), (5, "--traces --list"), (6, "--list")] {
            entries[place].Invoke(&items, None).unwrap();
            let began = Instant::now();
            while !told.exists() {
                assert!(began.elapsed().as_secs() < 30, "the program was not started");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let lines: String = photos.iter().map(|path| format!("{}\n", path.display())).collect();
            assert_eq!(fs::read_to_string(&told).unwrap(), format!("{words}|{lines}"));
            fs::remove_file(&told).unwrap();
        }

        for foreign in [make(&["note.xyz"]), vec![folder.clone()], make(&["one.heic", "plain"])] {
            assert_eq!(menu.GetState(&marked(&foreign), false).unwrap(), ECS_HIDDEN.0 as u32, "{foreign:?}");
        }

        let thousand: Vec<_> = (0..1000).map(|place| folder.join(format!("photo {place}.heic"))).collect();
        thousand.iter().for_each(|path| fs::write(path, "x").unwrap());
        let items = marked(&thousand);
        let mut times: Vec<_> = (0..9)
            .map(|_| {
                let began = Instant::now();
                assert_eq!(menu.GetState(&items, false).unwrap(), ECS_ENABLED.0 as u32);
                assert_eq!(inside(&menu).len(), 7);
                began.elapsed()
            })
            .collect();
        println!("a thousand files, first {:?}", times[0]);
        times.sort();
        println!("a thousand files, median {:?}, longest {:?}", times[4], times[8]);
        assert!(times[8].as_millis() < 20, "the menu takes {:?}", times[8]);

        drop((entries, menu, maker));
        assert_eq!(can_unload(), S_OK);
    }
    // The library stays loaded until this process ends, so its file stays with it.
    let _ = fs::remove_dir_all(folder);
}
