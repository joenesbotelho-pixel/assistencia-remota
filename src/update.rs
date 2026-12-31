//! Atualização pelo GitHub: vê a última versão publicada, baixa o instalador, confere o
//! SHA-256 e o executa. Nada é instalado sem a pessoa clicar.
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;

const LATEST: &str = "https://api.github.com/repos/joenesbotelho-pixel/assistencia-remota/releases/latest";
const MAX: u64 = 300 << 20;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(New),
    /// De 0 a 1.
    Downloading(f32),
    /// Baixado e conferido.
    Ready(PathBuf),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct New {
    pub version: String,
    url: String,
    sha: String,
    size: u64,
}

#[derive(Clone, Default)]
pub struct Updater(Arc<Mutex<State>>);

impl Updater {
    pub fn state(&self) -> State {
        self.0.lock().unwrap().clone()
    }

    pub fn fail(&self, e: String) {
        self.set(State::Failed(e));
    }

    fn set(&self, s: State) {
        *self.0.lock().unwrap() = s;
    }

    /// `quiet`: na abertura do app, falta de internet não é assunto.
    pub fn check(&self, rt: &Handle, quiet: bool) {
        let me = self.clone();
        me.set(State::Checking);
        rt.spawn(async move {
            me.set(match latest().await {
                Ok(Some(n)) => State::Available(n),
                Ok(None) => State::UpToDate,
                Err(_) if quiet => State::Idle,
                Err(e) => State::Failed(e),
            });
        });
    }

    pub fn download(&self, rt: &Handle, n: New) {
        let me = self.clone();
        me.set(State::Downloading(0.0));
        rt.spawn(async move {
            me.set(match fetch(&n, |p| me.set(State::Downloading(p))).await {
                Ok(p) => State::Ready(p),
                Err(e) => State::Failed(e),
            });
        });
    }
}

/// Começa a instalar; o app precisa fechar em seguida, e o instalador o reabre.
pub fn install(file: &PathBuf) -> Result<(), String> {
    std::process::Command::new(file).args(["/S", "/ATUALIZAR"]).spawn().map(drop).map_err(|e| format!("Não consegui abrir o instalador: {e}"))
}

fn client() -> Result<reqwest::Client, String> {
    // Só HTTPS, também nos redirecionamentos.
    let secure = !cfg!(debug_assertions);
    reqwest::Client::builder().tls_backend_native().https_only(secure).user_agent("AssistenciaRemota").connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())
}

fn source() -> String {
    // Servidor de teste, só na versão de desenvolvimento.
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("ATUALIZAR_DE") {
        return u;
    }
    LATEST.into()
}

async fn latest() -> Result<Option<New>, String> {
    let offline = |_| "Não consegui falar com o GitHub. Confira sua internet.".to_string();
    let r = client()?.get(source()).send().await.map_err(offline)?;
    if r.status() == 404 {
        return Err("Ainda não há versão publicada para baixar.".into());
    }
    let text = r.error_for_status().map_err(|e| format!("O GitHub respondeu com erro: {e}"))?.text().await.map_err(offline)?;
    newer(&serde_json::from_str(&text).map_err(|_| "Resposta inesperada do GitHub.")?, VERSION)
}

fn number(v: &str) -> Option<[u32; 3]> {
    let mut p = v.trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let n = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(n)
}

/// A versão publicada, se for mais nova que `current` e trouxer um instalador conferível.
fn newer(v: &Value, current: &str) -> Result<Option<New>, String> {
    let tag = v["tag_name"].as_str().and_then(|t| Some((number(t)?, t))).ok_or("Versão sem número no GitHub.")?;
    if Some(tag.0) <= number(current) {
        return Ok(None);
    }
    let file = v["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.starts_with("Instalar-") && n.ends_with(".exe")));
    let new = file.and_then(|a| {
        let sha = a["digest"].as_str()?.strip_prefix("sha256:").filter(|s| s.len() == 64)?.to_lowercase();
        Some(New { version: tag.1.trim_start_matches('v').into(), url: a["browser_download_url"].as_str()?.into(), sha, size: a["size"].as_u64().filter(|s| *s <= MAX)? })
    });
    new.map(Some).ok_or_else(|| "A versão nova não tem um instalador que dê para conferir.".into())
}

async fn fetch(n: &New, progress: impl Fn(f32)) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    let broke = |e: String| format!("O download parou: {e}");
    let mut r = client()?.get(&n.url).send().await.and_then(|r| r.error_for_status()).map_err(|e| broke(e.to_string()))?;
    // Pasta nova: outro programa não consegue deixar algo esperando neste lugar.
    let dir = std::env::temp_dir().join(format!("AssistenciaRemota-{}", crate::p2p::new_password()));
    std::fs::create_dir(&dir).map_err(|e| broke(e.to_string()))?;
    let path = dir.join(format!("Instalar-AssistenciaRemota-{}.exe", n.version));
    let mut f = tokio::fs::File::create_new(&path).await.map_err(|e| broke(e.to_string()))?;
    let (mut sum, mut got) = (Sha256::new(), 0u64);
    while let Some(b) = r.chunk().await.map_err(|e| broke(e.to_string()))? {
        got += b.len() as u64;
        if got > n.size {
            break;
        }
        sum.update(&b);
        f.write_all(&b).await.map_err(|e| broke(e.to_string()))?;
        progress(got as f32 / n.size as f32);
    }
    f.flush().await.map_err(|e| broke(e.to_string()))?;
    drop(f);
    let hash: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != n.size || hash != n.sha {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("O arquivo baixado não confere com o publicado, então foi apagado.".into());
    }
    Ok(path)
}

/// Caminho inteiro, menos instalar: `ATUALIZAR_DE=<endereço> AssistenciaRemota atualizar`.
#[cfg(debug_assertions)]
pub fn try_out() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let r = rt.block_on(async {
        match latest().await? {
            Some(n) => fetch(&n, |_| ()).await.map(|p| format!("baixado e conferido: {} bytes", std::fs::metadata(p).unwrap().len())),
            None => Ok("já é a mais nova".into()),
        }
    });
    println!("{r:?}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn so_oferece_versao_mais_nova_e_conferivel() {
        let v = |tag: &str, digest: &str| json!({ "tag_name": tag, "assets": [
            { "name": "SHA256SUMS.txt" },
            { "name": "Instalar-AssistenciaRemota.exe", "digest": digest, "browser_download_url": "https://x/y.exe", "size": 10 } ] });
        let ok = format!("sha256:{}", "a".repeat(64));
        assert_eq!(newer(&v("v0.10.0", &ok), "0.9.9").unwrap().unwrap().version, "0.10.0");
        assert_eq!(newer(&v("v0.3.0", &ok), "0.3.0"), Ok(None));
        assert_eq!(newer(&v("v0.2.9", &ok), "0.3.0"), Ok(None));
        assert!(newer(&v("v9.0.0", ""), "0.3.0").is_err(), "sem soma não instala");
        assert!(newer(&v("nova", &ok), "0.3.0").is_err());
    }
}
