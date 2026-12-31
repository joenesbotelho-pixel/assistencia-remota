//! Rede direta entre os dois computadores, herdada do Prosa. O link leva a chave pública
//! de quem compartilha, achada na DHT do BitTorrent, e uma senha sorteada a cada vez.
//! A conexão é QUIC cifrada, direta sempre que os roteadores deixam.
use crate::tunnel::Pace;
use futures_util::future::{select, BoxFuture, Either};
use iroh::dns::{BoxIter, DnsError, DnsResolver, FallbackMode, Resolver, TxtRecordData};
use iroh::endpoint::{presets, Connection, QuicTransportConfig};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use iroh_mainline_address_lookup::DhtAddressLookup;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ALPN: &[u8] = b"assistencia/1";

/// `assistencia:?pc=<chave>&senha=<32 dígitos>`
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub pc: EndpointId,
    /// Sem ela não se chega nem ao pedido de permissão: a chave pública aparece na DHT.
    pub senha: String,
}

impl Link {
    pub fn parse(s: &str) -> Option<Link> {
        let query = s.trim().strip_prefix("assistencia:?")?;
        let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k));
        let senha = get("senha=").filter(|c| c.len() == 32 && c.bytes().all(|b| b.is_ascii_hexdigit()))?;
        Some(Link { pc: get("pc=")?.parse().ok()?, senha: senha.into() })
    }
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "assistencia:?pc={}&senha={}", self.pc, self.senha)
    }
}

/// 128 bits do gerador criptográfico.
pub fn new_password() -> String {
    SecretKey::generate().to_bytes()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Pergunta ao sistema e aos DNS públicos ao mesmo tempo e fica com quem responder antes.
/// O iroh consulta só três servidores por vez, na ordem do sistema: se os primeiros do
/// provedor estão mudos, o prazo acaba antes dos outros, e a rede não é publicada nem achada.
#[derive(Debug)]
struct Dns {
    system: DnsResolver,
    public: DnsResolver,
}

const DNS_WAIT: Duration = Duration::from_secs(5);

impl Dns {
    fn new() -> Dns {
        Dns {
            system: DnsResolver::builder().with_system_defaults().with_fallback_mode(FallbackMode::Never).build(),
            public: DnsResolver::builder().with_fallback_mode(FallbackMode::Eager).build(),
        }
    }
}

/// A primeira resposta boa; se nenhuma vier, o erro de `a`.
async fn first<T>(a: impl Future<Output = Result<T, DnsError>>, b: impl Future<Output = Option<T>>) -> Result<T, DnsError> {
    match select(std::pin::pin!(a), std::pin::pin!(b)).await {
        Either::Left((Ok(v), _)) | Either::Right((Some(v), _)) => Ok(v),
        Either::Left((Err(e), b)) => b.await.ok_or(e),
        Either::Right((None, a)) => a.await,
    }
}

fn v4(ip: IpAddr) -> Option<Ipv4Addr> {
    if let IpAddr::V4(ip) = ip { Some(ip) } else { None }
}

fn v6(ip: IpAddr) -> Option<Ipv6Addr> {
    if let IpAddr::V6(ip) = ip { Some(ip) } else { None }
}

fn boxed<T: Send + 'static>(all: impl Iterator<Item = T>) -> BoxIter<T> {
    Box::new(all.collect::<Vec<_>>().into_iter())
}

/// Endereços pelo próprio sistema, que sabe pular um DNS mudo.
async fn by_system<T: Send + 'static>(host: String, pick: fn(IpAddr) -> Option<T>) -> Option<BoxIter<T>> {
    let mut all = tokio::net::lookup_host((host.trim_end_matches('.'), 0)).await.ok()?.filter_map(|a| pick(a.ip())).peekable();
    all.peek()?;
    Some(boxed(all))
}

impl Resolver for Dns {
    fn lookup_ipv4(&self, host: String) -> BoxFuture<'static, Result<BoxIter<Ipv4Addr>, DnsError>> {
        let dns = self.public.clone();
        Box::pin(async move {
            let system = by_system(host.clone(), v4);
            first(async { Ok(boxed(dns.lookup_ipv4(host, DNS_WAIT).await?.filter_map(v4))) }, system).await
        })
    }

    fn lookup_ipv6(&self, host: String) -> BoxFuture<'static, Result<BoxIter<Ipv6Addr>, DnsError>> {
        let dns = self.public.clone();
        Box::pin(async move {
            let system = by_system(host.clone(), v6);
            first(async { Ok(boxed(dns.lookup_ipv6(host, DNS_WAIT).await?.filter_map(v6))) }, system).await
        })
    }

    fn lookup_txt(&self, host: String) -> BoxFuture<'static, Result<BoxIter<TxtRecordData>, DnsError>> {
        let (public, system) = (self.public.clone(), self.system.clone());
        Box::pin(async move {
            async fn ask(dns: DnsResolver, host: String) -> Result<BoxIter<TxtRecordData>, DnsError> {
                Ok(boxed(dns.lookup_txt(host, DNS_WAIT).await?))
            }
            first(ask(public, host.clone()), async { ask(system, host).await.ok() }).await
        })
    }

    fn clear_cache(&self) {
        self.system.clear_cache();
        self.public.clear_cache();
    }

    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(Dns::new())
    }
}

async fn endpoint(pace: Pace) -> Result<Endpoint, String> {
    // Se o outro lado some sem avisar, a vaga fica livre logo.
    let quic = QuicTransportConfig::builder().congestion_controller_factory(Arc::new(pace)).datagram_send_buffer_size(8 << 20).datagram_receive_buffer_size(Some(8 << 20)).keep_alive_interval(Duration::from_secs(2)).max_idle_timeout(Duration::from_secs(10).try_into().ok()).build();
    Endpoint::builder(presets::N0)
        .alpns(vec![ALPN.to_vec()])
        .address_lookup(DhtAddressLookup::builder())
        .dns_resolver(DnsResolver::custom(Dns::new()))
        .transport_config(quic)
        .bind()
        .await
        .map_err(|e| format!("Não consegui abrir a rede: {e}"))
}

/// Põe este computador no ar, com uma chave nova. `false` se está sem internet; a rede
/// local ainda pode servir.
pub async fn host(pace: Pace) -> Result<(Endpoint, bool), String> {
    let ep = endpoint(pace).await?;
    let online = tokio::time::timeout(Duration::from_secs(10), ep.online()).await.is_ok();
    Ok((ep, online))
}

/// Acha o outro computador e conecta.
pub async fn join(to: impl Into<EndpointAddr>) -> Result<(Endpoint, Connection), String> {
    let (ep, to) = (endpoint(Pace::default()).await?, to.into());
    // Um link recém-criado leva alguns segundos para aparecer, então insiste.
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        match tokio::time::timeout_at(deadline.into(), ep.connect(to.clone(), ALPN)).await {
            Ok(Ok(c)) => return Ok((ep, c)),
            Ok(Err(e)) if Instant::now() + Duration::from_secs(2) < deadline => {
                eprintln!("rede: {e}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            _ => break,
        }
    }
    // Sem os servidores de apoio, o problema está deste lado, não no do outro.
    Err(match tokio::time::timeout(Duration::ZERO, ep.online()).await {
        Ok(()) => "Ninguém atendeu. Quem mandou o link precisa estar com o compartilhamento aberto.".into(),
        Err(_) => "Este computador não alcançou os servidores que ajudam a achar o outro. Confira sua internet e tente de novo.".into(),
    })
}

/// Ida e volta até o outro lado e se a ligação é direta.
pub fn path(c: &Connection) -> (Duration, bool) {
    let paths = c.paths();
    let found = paths.iter().find(|p| p.is_selected()).map(|p| (p.rtt(), p.is_ip()));
    found.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_vai_e_volta() {
        let l = Link { pc: SecretKey::generate().public(), senha: new_password() };
        assert_eq!(Link::parse(&format!("  {l}\n")), Some(l.clone()));
        assert_eq!(Link::parse(&l.to_string().replace("&senha=", "&senha=zz")), None);
        assert_eq!(Link::parse("prosa:?rede=abc"), None);
        assert_ne!(new_password(), new_password());
    }
}
