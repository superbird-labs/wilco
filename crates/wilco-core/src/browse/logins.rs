//! Saved logins, sealed. Written new after the design of superworkspace `service/store.py` and
//! Surogates `profiles.py` (design only): files instead of SQLite, AEAD instead of an HMAC
//! stream, the same key wrapping and binding.
//!
//! The master key lives only in the desktop keyring (Secret Service). Each login has its own data
//! key, wrapped by the master key; both seals name the login's id, so a file moved to another id
//! will not open.
use super::session::{self, Session};
// used on some OSes, or only by tests on some
#[allow(unused_imports)]
use crate::platform::process::HeldStart;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(target_os = "linux")]
use zbus::blocking::{Connection, MessageIterator};
#[cfg(target_os = "linux")]
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Type, Value};
use zeroize::Zeroizing;

pub const NO_KEYRING: &str =
    "Saved logins need a desktop keyring, such as GNOME Keyring. Browse still works signed out.";
pub const CANT_OPEN: &str = "Can't be opened any more. Sign in again.";
#[cfg(target_os = "linux")]
const BAD_KEY: &str = "The keyring holds a Wilco key that is not 32 bytes. Remove \"Wilco saved logins\" from the keyring, then sign in to each login again.";
const GONE: &str = "That saved login is gone.";
pub const LOCKED: &str = "The keyring stayed locked. Unlock it and try again.";
pub const SEVERAL: &str = "The keyring holds more than one \"Wilco saved logins\" key, and they differ. Remove the extra ones, keeping the one in the default keyring.";
pub const NOT_PRIVATE: &str = "Wilco's saved logins folder could not be made private (only you may open it), so nothing was written. Check that it is a folder of yours.";

/// Where the master key is kept.
pub trait Keyring: Send + Sync {
    fn get(&self) -> Result<Option<[u8; 32]>, String>;
    fn put(&self, key: &[u8; 32]) -> Result<(), String>;
}

#[cfg(target_os = "linux")]
/// The Secret Service on one D-Bus bus.
pub struct SecretService {
    address: String,
    /// Set by the caller to give up waiting on the keyring's unlock dialog.
    stop: Arc<AtomicBool>,
    /// How long the unlock dialog is waited on.
    wait: Duration,
}

#[cfg(target_os = "linux")]
/// The Secret Service on the app's own session bus.
pub fn session() -> SecretService {
    at(&std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default())
}

#[cfg(target_os = "linux")]
pub fn at(address: &str) -> SecretService {
    SecretService {
        address: address.to_string(),
        stop: Arc::default(),
        wait: UNLOCK,
    }
}

#[cfg(target_os = "linux")]
impl SecretService {
    /// Gives up waiting on the unlock dialog once `stop` is set.
    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = stop;
        self
    }
}

#[cfg(target_os = "linux")]
const DEST: &str = "org.freedesktop.secrets";
#[cfg(target_os = "linux")]
const ROOT: &str = "/org/freedesktop/secrets";
#[cfg(target_os = "linux")]
const SERVICE: &str = "org.freedesktop.Secret.Service";
#[cfg(target_os = "linux")]
const LABEL: &str = "Wilco saved logins";
#[cfg(target_os = "linux")]
const CALL: Duration = Duration::from_secs(25);
#[cfg(target_os = "linux")]
const UNLOCK: Duration = Duration::from_secs(120);

#[cfg(target_os = "linux")]
fn attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", "wilco"), ("purpose", "saved-logins")])
}

#[cfg(target_os = "linux")]
fn call<B, R>(c: &Connection, path: &str, iface: &str, method: &str, body: &B) -> zbus::Result<R>
where
    B: Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + Type,
{
    c.call_method(Some(DEST), path, Some(iface), method, body)?
        .body()
        .deserialize()
}

#[cfg(target_os = "linux")]
fn refused() -> zbus::Error {
    zbus::Error::Failure("refused".into())
}

#[cfg(target_os = "linux")]
/// The error lines that say more than `NO_KEYRING`; every other failure is no keyring.
fn why(e: zbus::Error) -> String {
    match e {
        zbus::Error::Failure(m) if m == LOCKED || m == SEVERAL => m,
        _ => NO_KEYRING.into(),
    }
}

#[cfg(target_os = "linux")]
const PROMPT: &str = "org.freedesktop.Secret.Prompt";

#[cfg(target_os = "linux")]
impl SecretService {
    /// Waits for the keyring's own unlock dialog to be answered, until `wait` passes or `stop` is
    /// set; then the dialog is dismissed. Dismissed, by the person or by the wait, is locked.
    fn prompted(&self, c: &Connection, prompt: &OwnedObjectPath) -> zbus::Result<()> {
        use futures_lite::{future, StreamExt};
        if prompt.as_str() == "/" {
            return Ok(());
        }
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(PROMPT)?
            .member("Completed")?
            .path(prompt.as_str())?
            .build();
        let mut answers = MessageIterator::for_match_rule(rule, c, Some(4))?.into_inner();
        call::<_, ()>(c, prompt.as_str(), PROMPT, "Prompt", &"")?;
        let deadline = Instant::now() + self.wait;
        let answer = loop {
            if self.stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                let _ = call::<_, ()>(c, prompt.as_str(), PROMPT, "Dismiss", &());
                return Err(zbus::Error::Failure(LOCKED.into()));
            }
            let tick = async {
                async_io::Timer::after(Duration::from_millis(100)).await;
                None
            };
            let next = async { Some(answers.next().await) };
            if let Some(a) = async_io::block_on(future::or(next, tick)) {
                break a;
            }
        };
        let (dismissed, _): (bool, OwnedValue) =
            answer.ok_or_else(refused)??.body().deserialize()?;
        if dismissed {
            return Err(zbus::Error::Failure(LOCKED.into()));
        }
        Ok(())
    }

    fn unlock(&self, c: &Connection, objects: &[OwnedObjectPath]) -> zbus::Result<()> {
        let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            call(c, ROOT, SERVICE, "Unlock", &objects)?;
        self.prompted(c, &prompt)
    }
}

#[cfg(target_os = "linux")]
impl SecretService {
    /// A connection and a "plain" transfer session (Ruling 9): the key crosses only the bus.
    fn connect(&self) -> zbus::Result<(Connection, OwnedObjectPath)> {
        let c = zbus::blocking::connection::Builder::address(self.address.as_str())?
            .method_timeout(CALL)
            .build()?;
        let (_, s): (OwnedValue, OwnedObjectPath) = call(
            &c,
            ROOT,
            SERVICE,
            "OpenSession",
            &("plain", Value::from("")),
        )?;
        Ok((c, s))
    }

    /// `None` only when the keyring holds no Wilco item at all: an item that could not be read
    /// is an error, or a new key would replace the one every saved login is sealed with.
    fn read(&self) -> zbus::Result<Option<Zeroizing<Vec<u8>>>> {
        let (c, session) = self.connect()?;
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            call(&c, ROOT, SERVICE, "SearchItems", &attributes())?;
        let items = if unlocked.is_empty() {
            if locked.is_empty() {
                return Ok(None);
            }
            self.unlock(&c, &locked)?;
            locked
        } else {
            unlocked
        };
        let found: HashMap<OwnedObjectPath, (OwnedObjectPath, Vec<u8>, Vec<u8>, String)> =
            call(&c, ROOT, SERVICE, "GetSecrets", &(&items, &session))?;
        let found: Vec<(OwnedObjectPath, Zeroizing<Vec<u8>>)> = found
            .into_iter()
            .map(|(item, s)| (item, Zeroizing::new(s.2)))
            .collect();
        if items.iter().any(|i| !found.iter().any(|(f, _)| f == i)) {
            return Err(refused());
        }
        // several Wilco items: the default collection's first; keys that differ are never guessed
        let default = call::<_, OwnedObjectPath>(&c, ROOT, SERVICE, "ReadAlias", &"default")
            .map(|d| format!("{}/", d.as_str()))
            .unwrap_or_default();
        let inside = |i: &OwnedObjectPath| default.len() > 2 && i.as_str().starts_with(&default);
        let preferred: Vec<_> = found.iter().filter(|(i, _)| inside(i)).collect();
        let pool = if preferred.is_empty() {
            found.iter().collect()
        } else {
            preferred
        };
        if pool.iter().any(|(_, k)| k != &pool[0].1) {
            return Err(zbus::Error::Failure(SEVERAL.into()));
        }
        Ok(Some(pool[0].1.clone()))
    }

    fn write(&self, key: &[u8; 32]) -> zbus::Result<()> {
        let (c, session) = self.connect()?;
        let collection: OwnedObjectPath = call(&c, ROOT, SERVICE, "ReadAlias", &"default")?;
        if collection.as_str() == "/" {
            return Err(refused());
        }
        self.unlock(&c, std::slice::from_ref(&collection))?;
        let properties = HashMap::from([
            ("org.freedesktop.Secret.Item.Label", Value::from(LABEL)),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes()),
            ),
        ]);
        let secret = (
            &session,
            Vec::<u8>::new(),
            &key[..],
            "application/octet-stream",
        );
        let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = call(
            &c,
            collection.as_str(),
            "org.freedesktop.Secret.Collection",
            "CreateItem",
            &(properties, secret, true),
        )?;
        if item.as_str() == "/" {
            self.prompted(&c, &prompt)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl Keyring for SecretService {
    fn get(&self) -> Result<Option<[u8; 32]>, String> {
        match self.read().map_err(why)? {
            None => Ok(None),
            Some(k) => Ok(Some(k[..].try_into().map_err(|_| BAD_KEY.to_string())?)),
        }
    }
    fn put(&self, key: &[u8; 32]) -> Result<(), String> {
        self.write(key).map_err(why)
    }
}

const VERSION: u8 = 1;
const NONCE: usize = 24;
const WRAPPED: usize = 32 + 16;
const HEAD: usize = 1 + NONCE + WRAPPED + NONCE;

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the system has no random numbers");
    b
}

/// `0x01` ‖ nonce₁ ‖ the login's data key sealed by the master key (aad `dek:<id>`) ‖ nonce₂ ‖
/// `plain` sealed by the data key (aad `session:<id>`). A fresh data key and nonces each time.
pub fn seal(master: &[u8; 32], id: &str, plain: &[u8]) -> Vec<u8> {
    let dek = Zeroizing::new(random::<32>());
    let (n1, n2) = (random::<NONCE>(), random::<NONCE>());
    let lock = |key: &[u8; 32], nonce: &[u8; NONCE], msg: &[u8], aad: String| {
        XChaCha20Poly1305::new(key.into())
            .encrypt(
                nonce.into(),
                Payload {
                    msg,
                    aad: aad.as_bytes(),
                },
            )
            .expect("sealing never fails for a message this size")
    };
    let mut out = vec![VERSION];
    out.extend_from_slice(&n1);
    out.extend(lock(master, &n1, &dek[..], format!("dek:{id}")));
    out.extend_from_slice(&n2);
    out.extend(lock(&dek, &n2, plain, format!("session:{id}")));
    out
}

/// The plain bytes, or `CANT_OPEN` for a wrong key, another id, or any change to the file.
pub fn unseal(master: &[u8; 32], id: &str, sealed: &[u8]) -> Result<Vec<u8>, String> {
    let cant = |_| CANT_OPEN.to_string();
    if sealed.len() < HEAD + 16 || sealed[0] != VERSION {
        return Err(CANT_OPEN.into());
    }
    let (n1, rest) = sealed[1..].split_at(NONCE);
    let (wrapped, rest) = rest.split_at(WRAPPED);
    let (n2, body) = rest.split_at(NONCE);
    let open = |key: &[u8], nonce: &[u8], msg: &[u8], aad: String| {
        XChaCha20Poly1305::new(key.into()).decrypt(
            nonce.into(),
            Payload {
                msg,
                aad: aad.as_bytes(),
            },
        )
    };
    let dek = Zeroizing::new(open(master, n1, wrapped, format!("dek:{id}")).map_err(cant)?);
    open(&dek, n2, body, format!("session:{id}")).map_err(cant)
}

fn yes() -> bool {
    true
}
/// One saved login as `logins.json` keeps it, in the clear: nothing here is a secret.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub home: String,
    pub domains: Vec<String>,
    pub created: u64,
    pub last_used: Option<u64>,
    /// "The crew may use it".
    #[serde(default = "yes")]
    pub crew: bool,
    /// "Outside apps may use it".
    #[serde(default)]
    pub outside: bool,
}

pub struct Logins {
    dir: PathBuf,
    keyring: Box<dyn Keyring>,
    /// One change to `logins.json` at a time.
    busy: Mutex<()>,
}

/// `dir` is `folders::data_dir()/logins`; it is made (or made private again) here.
pub fn open(dir: PathBuf, keyring: Box<dyn Keyring>) -> Logins {
    // a folder that can't be made shows when saving
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Logins {
        dir,
        keyring,
        busy: Mutex::new(()),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Logins {
    fn sealed(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.sealed"))
    }

    fn rows(&self) -> Result<Vec<Row>, String> {
        match std::fs::read(self.dir.join("logins.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(format!("Wilco can't read its list of saved logins: {e}.")),
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| format!("Wilco's list of saved logins is damaged: {e}.")),
        }
    }

    /// Written whole to a private temp file in the same folder, then renamed over the old one.
    /// The folder is a real folder of this user's, open to nobody else; tightened once if not.
    #[cfg(unix)]
    fn private(&self) -> Result<(), String> {
        let ours = |m: &std::fs::Metadata| m.is_dir() && m.uid() == unsafe { libc::getuid() };
        let ok = || {
            std::fs::symlink_metadata(&self.dir)
                .is_ok_and(|m| ours(&m) && m.permissions().mode() & 0o777 == 0o700)
        };
        if !ok() && std::fs::symlink_metadata(&self.dir).is_ok_and(|m| ours(&m)) {
            let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        }
        ok().then_some(()).ok_or_else(|| NOT_PRIVATE.to_string())
    }

    /// On Windows the person's own app data folder is theirs alone already: the folder need only
    /// be a real one, never a link or junction to somewhere else.
    #[cfg(windows)]
    fn private(&self) -> Result<(), String> {
        std::fs::symlink_metadata(&self.dir)
            .is_ok_and(|m| m.is_dir())
            .then_some(())
            .ok_or_else(|| NOT_PRIVATE.to_string())
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.private()?;
        let why = |e: std::io::Error| format!("Wilco can't write its saved logins: {e}.");
        let mut f = tempfile::NamedTempFile::new_in(&self.dir).map_err(why)?;
        #[cfg(unix)]
        f.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(why)?;
        f.write_all(bytes).map_err(why)?;
        f.as_file().sync_all().map_err(why)?;
        f.persist(self.dir.join(name)).map_err(|e| why(e.error))?;
        // the rename itself reaches the disk (Windows opens no folder as a file; NTFS logs it)
        #[cfg(unix)]
        std::fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(why)?;
        Ok(())
    }

    fn write_rows(&self, rows: &[Row]) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(rows).map_err(|e| e.to_string())?;
        self.write("logins.json", &json)
    }

    /// Change one row, found by id (ids come only from the list, never from a path).
    fn change(&self, id: &str, f: impl FnOnce(&mut Row)) -> Result<(), String> {
        let _busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = self.rows()?;
        let row = rows.iter_mut().find(|r| r.id == id).ok_or(GONE)?;
        f(row);
        self.write_rows(&rows)
    }

    fn opened(&self, master: &[u8; 32], id: &str) -> Result<Session, String> {
        let bytes = std::fs::read(self.sealed(id)).map_err(|_| CANT_OPEN.to_string())?;
        let plain = Zeroizing::new(unseal(master, id, &bytes)?);
        serde_json::from_slice(&plain).map_err(|_| CANT_OPEN.to_string())
    }

    /// Whether the keyring can be reached: `NO_KEYRING`, or why not.
    pub fn keyring(&self) -> Result<(), String> {
        self.keyring.get().map(|_| ())
    }

    /// Every row, with `CANT_OPEN` beside a login the keyring's key no longer opens. With the
    /// keyring out of reach nothing is said about the logins themselves.
    pub fn list(&self) -> Vec<(Row, Option<&'static str>)> {
        let rows = self.rows().unwrap_or_default();
        let key = match self.keyring.get() {
            Ok(k) => k.map(Zeroizing::new),
            Err(_) => return rows.into_iter().map(|r| (r, None)).collect(),
        };
        rows.into_iter()
            .map(|r| {
                let opens = key.as_ref().is_some_and(|k| self.opened(k, &r.id).is_ok());
                (r, (!opens).then_some(CANT_OPEN))
            })
            .collect()
    }

    /// Seals `s` as a new login; the master key is made and put in the keyring on the first save.
    pub fn save(&self, name: &str, home: &str, s: &Session) -> Result<Row, String> {
        let (name, home) = (name.trim(), home.trim());
        if name.is_empty() || home.is_empty() {
            return Err("A saved login needs a name and a site.".into());
        }
        let _busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = self.rows()?;
        let master = match self.keyring.get()? {
            Some(k) => Zeroizing::new(k),
            None => {
                let k = Zeroizing::new(random::<32>());
                self.keyring.put(&k)?;
                k
            }
        };
        let id = random::<16>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let plain = Zeroizing::new(serde_json::to_vec(s).map_err(|e| e.to_string())?);
        self.write(&format!("{id}.sealed"), &seal(&master, &id, &plain))?;
        let row = Row {
            id: id.clone(),
            name: name.into(),
            home: home.into(),
            domains: session::domains(s),
            created: now(),
            last_used: None,
            crew: true,
            outside: false,
        };
        rows.push(row.clone());
        if let Err(e) = self.write_rows(&rows) {
            let _ = std::fs::remove_file(self.sealed(&id));
            return Err(e);
        }
        Ok(row)
    }

    /// The saved session, opened in memory. Never shown to the model or sent anywhere.
    pub fn load(&self, id: &str) -> Result<Session, String> {
        if !self.rows()?.iter().any(|r| r.id == id) {
            return Err(GONE.into());
        }
        let master = Zeroizing::new(self.keyring.get()?.ok_or(CANT_OPEN)?);
        self.opened(&master, id)
    }

    /// The two switches: "The crew may use it" and "Outside apps may use it".
    pub fn set(&self, id: &str, crew: Option<bool>, outside: Option<bool>) -> Result<(), String> {
        self.change(id, |r| {
            r.crew = crew.unwrap_or(r.crew);
            r.outside = outside.unwrap_or(r.outside);
        })
    }

    /// Marks the login used now; a failure only leaves the old time.
    pub fn touch(&self, id: &str) {
        let _ = self.change(id, |r| r.last_used = Some(now()));
    }

    /// Deletes the sealed file and the row.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = self.rows()?;
        let before = rows.len();
        rows.retain(|r| r.id != id);
        if rows.len() == before {
            return Err(GONE.into());
        }
        match std::fs::remove_file(self.sealed(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("Wilco can't remove the saved login: {e}."))
            }
            _ => {}
        }
        self.write_rows(&rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// A private folder on disk (never /tmp, which is RAM here), under the test's own cache.
    fn private() -> tempfile::TempDir {
        let base = dirs::home_dir().unwrap().join(".cache/wilco-tests");
        std::fs::create_dir_all(&base).unwrap();
        tempfile::Builder::new()
            .prefix("logins-")
            .tempdir_in(base)
            .unwrap()
    }

    /// A keyring in memory, shared so a test can change the key under a `Logins`.
    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Option<[u8; 32]>>>);
    impl Keyring for Memory {
        fn get(&self) -> Result<Option<[u8; 32]>, String> {
            Ok(*self.0.lock().unwrap())
        }
        fn put(&self, key: &[u8; 32]) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(*key);
            Ok(())
        }
    }

    struct Gone;
    impl Keyring for Gone {
        fn get(&self) -> Result<Option<[u8; 32]>, String> {
            Err(NO_KEYRING.into())
        }
        fn put(&self, _: &[u8; 32]) -> Result<(), String> {
            Err(NO_KEYRING.into())
        }
    }

    fn signed_in() -> Session {
        Session {
            cookies: vec![
                json!({"name": "sid", "value": "s3cr3t-value", "domain": ".linia.test",
                    "path": "/", "expires": -1, "session": true}),
                json!({"name": "pref", "value": "dark", "domain": "accounts.linia.test",
                    "path": "/", "expires": -1, "session": true}),
            ],
            storage: BTreeMap::from([(
                "http://linia.test".to_string(),
                BTreeMap::from([("token".to_string(), "st0rage-t0ken".to_string())]),
            )]),
            left_out: vec![],
        }
    }

    fn same(a: &Session, b: &Session) {
        assert_eq!(a.cookies, b.cookies);
        assert_eq!(a.storage, b.storage);
    }

    fn contains(hay: &[u8], needle: &str) -> bool {
        hay.windows(needle.len()).any(|w| w == needle.as_bytes())
    }

    fn sealed(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("{id}.sealed"))
    }

    #[test]
    fn the_secret_is_not_in_the_bytes() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        let row = l.save("Linia · Ana", "linia.test", &signed_in()).unwrap();
        for f in [sealed(&dir, &row.id), dir.join("logins.json")] {
            let bytes = std::fs::read(&f).unwrap();
            for secret in ["s3cr3t-value", "st0rage-t0ken", "\"sid\"", "\"token\""] {
                assert!(!contains(&bytes, secret), "{secret} in {}", f.display());
            }
        }
        same(&l.load(&row.id).unwrap(), &signed_in());
        assert_eq!(row.domains, vec!["accounts.linia.test", "linia.test"]);
        assert_eq!(row.name, "Linia · Ana");
        assert_eq!(row.home, "linia.test");
    }

    #[test]
    fn a_renamed_file_does_not_open() {
        let key = [7u8; 32];
        assert_eq!(
            unseal(&key, "b", &seal(&key, "a", b"{}")).unwrap_err(),
            CANT_OPEN
        );
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        let a = l.save("A", "linia.test", &signed_in()).unwrap();
        let b = l.save("B", "other.test", &Session::default()).unwrap();
        std::fs::copy(sealed(&dir, &a.id), sealed(&dir, &b.id)).unwrap();
        assert_eq!(l.load(&b.id).unwrap_err(), CANT_OPEN);
    }

    #[test]
    fn a_wrong_key_does_not_open() {
        let s = seal(&[1u8; 32], "a", b"plain");
        assert_eq!(unseal(&[2u8; 32], "a", &s).unwrap_err(), CANT_OPEN);
        assert_eq!(unseal(&[1u8; 32], "a", &s).unwrap(), b"plain");
    }

    #[test]
    fn a_tampered_or_short_file_does_not_open() {
        let key = [3u8; 32];
        let s = seal(&key, "a", b"plain words");
        for i in 0..s.len() {
            let mut bad = s.clone();
            bad[i] ^= 1;
            assert_eq!(unseal(&key, "a", &bad).unwrap_err(), CANT_OPEN, "byte {i}");
        }
        for n in 0..s.len() {
            assert_eq!(
                unseal(&key, "a", &s[..n]).unwrap_err(),
                CANT_OPEN,
                "{n} bytes"
            );
        }
        let mut longer = s.clone();
        longer.push(0);
        assert_eq!(unseal(&key, "a", &longer).unwrap_err(), CANT_OPEN);
    }

    #[test]
    fn two_seals_differ() {
        let key = [9u8; 32];
        let (a, b) = (seal(&key, "a", b"same"), seal(&key, "a", b"same"));
        assert_ne!(a, b);
        // the version byte, then a fresh wrapping nonce and a fresh sealing nonce
        assert_eq!(a[0], 1);
        assert_ne!(a[1..25], b[1..25]);
        assert_ne!(a[73..97], b[73..97]);
        assert_eq!(a.len(), 1 + 24 + 48 + 24 + 4 + 16);
    }

    #[test]
    fn no_keyring_means_refused_with_why() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Gone));
        assert_eq!(
            l.save("A", "linia.test", &signed_in()).unwrap_err(),
            NO_KEYRING
        );
        assert!(l.list().is_empty());
        // a login saved while there was a keyring
        let row = open(dir.clone(), Box::new(Memory::default()))
            .save("A", "linia.test", &signed_in())
            .unwrap();
        let l = open(dir, Box::new(Gone));
        assert_eq!(l.load(&row.id).unwrap_err(), NO_KEYRING);
        // the keyring being out of reach says nothing about the login itself
        assert_eq!(l.list(), vec![(row, None)]);
    }

    #[test]
    fn an_unknown_id_is_refused() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        l.save("A", "linia.test", &signed_in()).unwrap();
        std::fs::write(t.path().join("x.sealed"), b"not ours").unwrap();
        for id in ["nope", "../x", ""] {
            assert!(l.load(id).is_err());
            assert!(l.set(id, Some(false), None).is_err());
            assert!(l.remove(id).is_err());
        }
        assert!(t.path().join("x.sealed").exists());
        assert!(l.save(" ", "linia.test", &signed_in()).is_err());
        assert!(l.save("A", "", &signed_in()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        let t = private();
        let dir = t.path().join("logins");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let l = open(dir.clone(), Box::new(Memory::default()));
        let row = l.save("A", "linia.test", &signed_in()).unwrap();
        l.touch(&row.id);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("logins.json")), 0o600);
        assert_eq!(mode(&sealed(&dir, &row.id)), 0o600);
        // nothing else is left in the folder (no temp files)
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![format!("{}.sealed", row.id), "logins.json".into()]
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_logins_folder_that_is_a_junction_is_refused() {
        let t = private();
        let (real, dir) = (t.path().join("elsewhere"), t.path().join("logins"));
        std::fs::create_dir(&real).unwrap();
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            // cmd reads a `/` in a path as a switch
            .arg(dir.display().to_string().replace('/', "\\"))
            .arg(real.display().to_string().replace('/', "\\"))
            .output_held()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let l = open(dir.clone(), Box::new(Memory::default()));
        assert_eq!(
            l.save("A", "linia.test", &signed_in()).unwrap_err(),
            NOT_PRIVATE
        );
        assert_eq!(
            std::fs::read_dir(&real).unwrap().count(),
            0,
            "nothing written through it"
        );
    }

    #[test]
    fn rows_round_trip_with_defaults() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        let row = l.save("A", "linia.test", &signed_in()).unwrap();
        assert!(row.crew && !row.outside && row.last_used.is_none() && row.created > 0);
        l.set(&row.id, None, Some(true)).unwrap();
        l.set(&row.id, Some(false), None).unwrap();
        l.touch(&row.id);
        let again = &open(dir.clone(), Box::new(Memory::default())).list()[0].0;
        assert!(!again.crew && again.outside && again.last_used.is_some());
        // an old row without the switches
        let old = r#"[{"id":"0011","name":"Old","home":"linia.test","domains":[],"created":5,"last_used":null}]"#;
        std::fs::write(dir.join("logins.json"), old).unwrap();
        let rows = l.list();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.crew && !rows[0].0.outside);
    }

    #[test]
    fn a_key_that_no_longer_opens_marks_the_row() {
        let t = private();
        let dir = t.path().join("logins");
        let keyring = Memory::default();
        let l = open(dir.clone(), Box::new(keyring.clone()));
        let row = l.save("A", "linia.test", &signed_in()).unwrap();
        assert_eq!(l.list(), vec![(row.clone(), None)]);
        *keyring.0.lock().unwrap() = Some([0xAB; 32]);
        assert_eq!(l.list(), vec![(row.clone(), Some(CANT_OPEN))]);
        assert_eq!(l.load(&row.id).unwrap_err(), CANT_OPEN);
        // the key gone from the keyring opens nothing either
        *keyring.0.lock().unwrap() = None;
        assert_eq!(l.list(), vec![(row.clone(), Some(CANT_OPEN))]);
        assert_eq!(l.load(&row.id).unwrap_err(), CANT_OPEN);
    }

    #[test]
    fn remove_deletes_the_sealed_file_and_the_row() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        let a = l.save("A", "linia.test", &signed_in()).unwrap();
        let b = l.save("B", "other.test", &signed_in()).unwrap();
        l.remove(&a.id).unwrap();
        assert!(!sealed(&dir, &a.id).exists());
        assert_eq!(l.list(), vec![(b.clone(), None)]);
        assert!(l.load(&a.id).is_err());
        same(&l.load(&b.id).unwrap(), &signed_in());
    }

    /// The Secret Service, on a private bus of the tests' own.
    #[cfg(target_os = "linux")]
    mod secret_service {
        use super::*;
        use std::collections::HashMap;
        use std::os::unix::process::CommandExt;
        use std::process::{Child, Command, Stdio};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        use zbus::object_server::SignalEmitter;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

        /// A private `dbus-daemon` with no service files, so nothing on it can start a real keyring.
        struct Bus {
            child: Child,
            address: String,
        }
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
        fn bus(dir: &Path) -> Bus {
            let socket = dir.join("bus");
            let config = dir.join("bus.conf");
            std::fs::write(
                &config,
                format!(
                    r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
     "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
    <busconfig><type>session</type><listen>unix:path={}</listen>
    <policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy>
    </busconfig>"#,
                    socket.display()
                ),
            )
            .unwrap();
            let mut command = Command::new("dbus-daemon");
            command
                .arg(format!("--config-file={}", config.display()))
                .arg("--nofork")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            // the bus goes with the test process, even when the test is killed
            unsafe {
                command.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    Ok(())
                });
            }
            let child = command.spawn_held().unwrap();
            let start = Instant::now();
            while !socket.exists() {
                assert!(start.elapsed() < Duration::from_secs(5), "no bus");
                std::thread::sleep(Duration::from_millis(20));
            }
            Bus {
                child,
                address: format!("unix:path={}", socket.display()),
            }
        }

        #[test]
        fn a_bus_without_a_secret_service_says_no_keyring() {
            let t = private();
            let b = bus(t.path());
            assert_eq!(at(&b.address).get().unwrap_err(), NO_KEYRING);
            assert_eq!(at(&b.address).put(&[1; 32]).unwrap_err(), NO_KEYRING);
            assert_eq!(at("").get().unwrap_err(), NO_KEYRING);
            let nowhere = format!("unix:path={}", t.path().join("none").display());
            assert_eq!(at(&nowhere).get().unwrap_err(), NO_KEYRING);
        }

        /// A small Secret Service of the test's own, on the private bus: one collection, one item.
        #[derive(Default)]
        struct Store {
            key: Option<Vec<u8>>,
            locked: bool,
            dismiss: bool,
            algorithms: Vec<String>,
            label: Option<String>,
            attributes: Option<HashMap<String, String>>,
            searched: Vec<HashMap<String, String>>,
            prompts: usize,
            /// The prompt never answers (the person walked away from the dialog).
            silent: bool,
            dismissals: usize,
            /// More Wilco items: (path, key).
            extra: Vec<(String, Vec<u8>)>,
        }
        type Shared = Arc<Mutex<Store>>;
        const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
        const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
        const PROMPT: &str = "/org/freedesktop/secrets/prompt/1";
        fn path(p: &str) -> OwnedObjectPath {
            OwnedObjectPath::try_from(p).unwrap()
        }

        struct Service(Shared);
        #[zbus::interface(name = "org.freedesktop.Secret.Service")]
        impl Service {
            fn open_session(
                &self,
                algorithm: String,
                _input: OwnedValue,
            ) -> (OwnedValue, OwnedObjectPath) {
                self.0.lock().unwrap().algorithms.push(algorithm);
                (
                    OwnedValue::try_from(Value::from("")).unwrap(),
                    path("/org/freedesktop/secrets/session/1"),
                )
            }
            fn search_items(
                &self,
                attributes: HashMap<String, String>,
            ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
                let mut s = self.0.lock().unwrap();
                s.searched.push(attributes);
                let mut found: Vec<_> = s.key.iter().map(|_| path(ITEM)).collect();
                found.extend(s.extra.iter().map(|(p, _)| path(p)));
                if s.locked {
                    (vec![], found)
                } else {
                    (found, vec![])
                }
            }
            fn unlock(
                &self,
                objects: Vec<OwnedObjectPath>,
            ) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
                if self.0.lock().unwrap().locked {
                    (vec![], path(PROMPT))
                } else {
                    (objects, path("/"))
                }
            }
            fn get_secrets(
                &self,
                items: Vec<OwnedObjectPath>,
                session: OwnedObjectPath,
            ) -> HashMap<OwnedObjectPath, (OwnedObjectPath, Vec<u8>, Vec<u8>, String)> {
                let s = self.0.lock().unwrap();
                let mut out = HashMap::new();
                if s.locked {
                    return out;
                }
                let all = s.key.iter().map(|k| (ITEM.to_string(), k.clone()));
                for (p, key) in all.chain(s.extra.iter().cloned()) {
                    if items.iter().any(|i| i.as_str() == p) {
                        let secret = (
                            session.clone(),
                            vec![],
                            key,
                            "application/octet-stream".to_string(),
                        );
                        out.insert(path(&p), secret);
                    }
                }
                out
            }
            fn read_alias(&self, name: String) -> OwnedObjectPath {
                path(if name == "default" { COLLECTION } else { "/" })
            }
        }

        struct Collection(Shared);
        #[zbus::interface(name = "org.freedesktop.Secret.Collection")]
        impl Collection {
            fn create_item(
                &self,
                properties: HashMap<String, OwnedValue>,
                secret: (OwnedObjectPath, Vec<u8>, Vec<u8>, String),
                replace: bool,
            ) -> zbus::fdo::Result<(OwnedObjectPath, OwnedObjectPath)> {
                let mut s = self.0.lock().unwrap();
                if s.locked {
                    return Err(zbus::fdo::Error::Failed("locked".into()));
                }
                assert!(replace);
                s.label = properties
                    .get("org.freedesktop.Secret.Item.Label")
                    .map(|v| String::try_from(v.try_clone().unwrap()).unwrap());
                s.attributes = properties
                    .get("org.freedesktop.Secret.Item.Attributes")
                    .map(|v| HashMap::try_from(v.try_clone().unwrap()).unwrap());
                s.key = Some(secret.2);
                Ok((path(ITEM), path("/")))
            }
        }

        struct Prompt(Shared);
        #[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
        impl Prompt {
            async fn prompt(
                &self,
                _window: String,
                #[zbus(signal_emitter)] e: SignalEmitter<'_>,
            ) -> zbus::fdo::Result<()> {
                let dismissed = {
                    let mut s = self.0.lock().unwrap();
                    s.prompts += 1;
                    if s.silent {
                        return Ok(());
                    }
                    if !s.dismiss {
                        s.locked = false;
                    }
                    s.dismiss
                };
                Self::completed(&e, dismissed, Value::from(vec![path(ITEM)])).await?;
                Ok(())
            }
            fn dismiss(&self) {
                self.0.lock().unwrap().dismissals += 1;
            }
            #[zbus(signal)]
            async fn completed(
                e: &SignalEmitter<'_>,
                dismissed: bool,
                result: Value<'_>,
            ) -> zbus::Result<()>;
        }

        fn secret_service(address: &str, store: &Shared) -> zbus::blocking::Connection {
            zbus::blocking::connection::Builder::address(address)
                .unwrap()
                .name("org.freedesktop.secrets")
                .unwrap()
                .serve_at("/org/freedesktop/secrets", Service(store.clone()))
                .unwrap()
                .serve_at(COLLECTION, Collection(store.clone()))
                .unwrap()
                .serve_at(PROMPT, Prompt(store.clone()))
                .unwrap()
                .build()
                .unwrap()
        }

        #[test]
        fn the_secret_service_keeps_the_key() {
            let t = private();
            let b = bus(t.path());
            let store = Shared::default();
            let _service = secret_service(&b.address, &store);
            let keyring = at(&b.address);
            assert_eq!(keyring.get().unwrap(), None);
            let key = [0x5A; 32];
            keyring.put(&key).unwrap();
            assert_eq!(keyring.get().unwrap(), Some(key));
            {
                let s = store.lock().unwrap();
                assert!(
                    s.algorithms.iter().all(|a| a == "plain"),
                    "{:?}",
                    s.algorithms
                );
                assert_eq!(s.label.as_deref(), Some("Wilco saved logins"));
                let ours = HashMap::from([
                    ("application".to_string(), "wilco".to_string()),
                    ("purpose".to_string(), "saved-logins".to_string()),
                ]);
                assert_eq!(s.attributes.as_ref(), Some(&ours));
                assert!(s.searched.iter().all(|a| a == &ours));
            }
            // a locked keyring asks the person to unlock it, then hands the key over
            store.lock().unwrap().locked = true;
            assert_eq!(keyring.get().unwrap(), Some(key));
            assert_eq!(store.lock().unwrap().prompts, 1);
            // the person saying no to the unlock is a locked keyring, never "no key" (a new key
            // would replace the one every saved login is sealed with)
            {
                let mut s = store.lock().unwrap();
                s.locked = true;
                s.dismiss = true;
            }
            assert_eq!(keyring.get().unwrap_err(), LOCKED);
            assert_eq!(keyring.put(&[1; 32]).unwrap_err(), LOCKED);
            assert_eq!(store.lock().unwrap().key.as_deref(), Some(&key[..]));
            let l = open(t.path().join("logins"), Box::new(at(&b.address)));
            assert_eq!(l.save("A", "linia.test", &signed_in()).unwrap_err(), LOCKED);
            assert_eq!(store.lock().unwrap().key.as_deref(), Some(&key[..]));
            // a key of the wrong size is refused, and not replaced
            {
                let mut s = store.lock().unwrap();
                s.locked = false;
                s.key = Some(vec![1, 2, 3]);
            }
            assert!(keyring.get().is_err());
        }

        #[test]
        fn logins_work_over_the_secret_service() {
            let t = private();
            let b = bus(t.path());
            let store = Shared::default();
            let _service = secret_service(&b.address, &store);
            let l = open(t.path().join("logins"), Box::new(at(&b.address)));
            let row = l.save("A", "linia.test", &signed_in()).unwrap();
            same(&l.load(&row.id).unwrap(), &signed_in());
            // the first save made the key; the second uses it
            let key = store.lock().unwrap().key.clone();
            let other = l.save("B", "other.test", &signed_in()).unwrap();
            assert_eq!(store.lock().unwrap().key, key);
            same(&l.load(&other.id).unwrap(), &signed_in());
        }

        #[test]
        fn a_locked_keyring_nobody_unlocks_gives_up() {
            let t = private();
            let b = bus(t.path());
            let store = Shared::default();
            let _service = secret_service(&b.address, &store);
            {
                let mut s = store.lock().unwrap();
                s.key = Some(vec![4; 32]);
                s.locked = true;
                s.silent = true;
            }
            let mut keyring = at(&b.address);
            keyring.wait = Duration::from_millis(300);
            let started = Instant::now();
            assert_eq!(keyring.get().unwrap_err(), LOCKED);
            assert_eq!(keyring.put(&[1; 32]).unwrap_err(), LOCKED);
            assert!(started.elapsed() < Duration::from_secs(3));
            assert_eq!(store.lock().unwrap().dismissals, 2);
            // stopped: gives up at once, long before the wait is over
            let stop = Arc::new(AtomicBool::new(false));
            let mut keyring = at(&b.address).with_stop(stop.clone());
            keyring.wait = Duration::from_secs(60);
            let stopper = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Relaxed);
            });
            let started = Instant::now();
            assert_eq!(keyring.get().unwrap_err(), LOCKED);
            assert!(started.elapsed() < Duration::from_secs(3));
            stopper.join().unwrap();
            assert_eq!(store.lock().unwrap().dismissals, 3);
            // the saved logins say the same
            let l = open(t.path().join("logins"), Box::new(keyring));
            assert_eq!(l.save("A", "linia.test", &signed_in()).unwrap_err(), LOCKED);
        }

        #[test]
        fn several_wilco_items_prefer_the_default_collection() {
            let t = private();
            let b = bus(t.path());
            let store = Shared::default();
            let _service = secret_service(&b.address, &store);
            let other = "/org/freedesktop/secrets/collection/other/1".to_string();
            let second = format!("{COLLECTION}/2");
            let set = |key: Option<Vec<u8>>, extra: Vec<(String, Vec<u8>)>| {
                let mut s = store.lock().unwrap();
                s.key = key;
                s.extra = extra;
            };
            let keyring = at(&b.address);
            set(Some(vec![1; 32]), vec![(other.clone(), vec![2; 32])]);
            assert_eq!(keyring.get().unwrap(), Some([1; 32]));
            set(
                None,
                vec![(other.clone(), vec![2; 32]), (second.clone(), vec![3; 32])],
            );
            assert_eq!(keyring.get().unwrap(), Some([3; 32]));
            set(Some(vec![1; 32]), vec![(second.clone(), vec![1; 32])]);
            assert_eq!(keyring.get().unwrap(), Some([1; 32]));
            set(Some(vec![1; 32]), vec![(second.clone(), vec![3; 32])]);
            assert_eq!(keyring.get().unwrap_err(), SEVERAL);
            let third = "/org/freedesktop/secrets/collection/third/1".to_string();
            set(None, vec![(other, vec![2; 32]), (third, vec![3; 32])]);
            assert_eq!(keyring.get().unwrap_err(), SEVERAL);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_private_is_tightened_or_refused() {
        let t = private();
        let dir = t.path().join("logins");
        let l = open(dir.clone(), Box::new(Memory::default()));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        l.save("A", "linia.test", &signed_in()).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        // a link put in the folder's place is refused, and nothing is written where it points
        let elsewhere = t.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::rename(&dir, t.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        assert_eq!(
            l.save("B", "linia.test", &signed_in()).unwrap_err(),
            NOT_PRIVATE
        );
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}
