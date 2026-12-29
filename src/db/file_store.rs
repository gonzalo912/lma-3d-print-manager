use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::models::print_file::{FileKey, model_format};

/// La carpeta donde se guardan los modelos y los G-code. La base guarda las rutas
/// relativas a esta carpeta, así se puede montar en otro lugar sin tocar la base.
pub(crate) struct FileStore {
    root: PathBuf,
}

impl FileStore {
    pub(crate) fn new(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    pub(crate) fn model_path(key: FileKey, file_name: &str) -> String {
        format!(
            "{}/{}.{}",
            key.print_request_id,
            key.file_number,
            model_format(file_name).extension()
        )
    }

    pub(crate) fn gcode_path(key: FileKey) -> String {
        format!("{}/{}.gcode", key.print_request_id, key.file_number)
    }

    pub(crate) fn absolute(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    pub(crate) fn create(&self, relative: &str, size: u64) -> io::Result<()> {
        let file = File::create(self.prepare(relative)?)?;
        file.set_len(size)
    }

    pub(crate) fn write(&self, relative: &str, bytes: &[u8]) -> io::Result<()> {
        fs::write(self.prepare(relative)?, bytes)
    }

    pub(crate) fn write_at(&self, relative: &str, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .open(self.absolute(relative))?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(bytes)
    }

    pub(crate) fn read(&self, relative: &str) -> io::Result<Vec<u8>> {
        fs::read(self.absolute(relative))
    }

    pub(crate) fn read_at(&self, relative: &str, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut file = File::open(self.absolute(relative))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::with_capacity(len);
        file.take(len as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(crate) fn len(&self, relative: &str) -> io::Result<u64> {
        fs::metadata(self.absolute(relative)).map(|metadata| metadata.len())
    }

    fn prepare(&self, relative: &str) -> io::Result<PathBuf> {
        let path = self.absolute(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> FileStore {
        let root =
            std::env::temp_dir().join(format!("lma-file-store-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&root);
        FileStore::new(&root).unwrap()
    }

    #[test]
    fn test_paths_are_relative_and_keep_the_model_extension() {
        let key = FileKey {
            print_request_id: 42,
            file_number: 3,
        };
        assert_eq!(FileStore::model_path(key, "Avión.STL"), "42/3.stl");
        assert_eq!(FileStore::model_path(key, "pieza.obj"), "42/3.obj");
        assert_eq!(FileStore::gcode_path(key), "42/3.gcode");
    }

    #[test]
    fn test_chunks_are_written_in_place_and_read_back() {
        let store = store("chunks");
        store.create("1/1.stl", 10).unwrap();
        store.write_at("1/1.stl", 5, b"fghij").unwrap();
        store.write_at("1/1.stl", 0, b"abcde").unwrap();

        assert_eq!(store.len("1/1.stl").unwrap(), 10);
        assert_eq!(store.read("1/1.stl").unwrap(), b"abcdefghij");
        assert_eq!(store.read_at("1/1.stl", 3, 4).unwrap(), b"defg");
        assert_eq!(store.read_at("1/1.stl", 8, 100).unwrap(), b"ij");
    }

    #[test]
    fn test_write_replaces_the_whole_file() {
        let store = store("write");
        store.write("2/1.gcode", b"G28\nG1 X10\n").unwrap();
        store.write("2/1.gcode", b"G28\n").unwrap();
        assert_eq!(store.read("2/1.gcode").unwrap(), b"G28\n");
    }

    #[test]
    fn test_missing_file_is_an_error() {
        let store = store("missing");
        assert!(store.read("9/9.stl").is_err());
        assert!(store.write_at("9/9.stl", 0, b"x").is_err());
    }
}
