use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper_util::client::legacy::connect::dns::{GaiResolver, Name};
use tower_service::Service;

use crate::doh::DohResolver;

/// Resolver installed on the HTTP connector: either the operating system
/// resolver or, when explicitly configured, DNS-over-HTTPS.
#[derive(Clone)]
pub(crate) enum NetworkResolver {
    System(GaiResolver),
    Doh(DohResolver),
}

impl NetworkResolver {
    pub(crate) fn system() -> Self {
        Self::System(GaiResolver::new())
    }

    pub(crate) fn doh(resolver: DohResolver) -> Self {
        Self::Doh(resolver)
    }
}

impl Service<Name> for NetworkResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        match self {
            Self::System(resolver) => resolver.poll_ready(cx),
            Self::Doh(_) => Poll::Ready(Ok(())),
        }
    }

    fn call(&mut self, name: Name) -> Self::Future {
        match self {
            Self::System(resolver) => {
                let mut resolver = resolver.clone();
                Box::pin(async move {
                    let addrs = resolver.call(name).await?;
                    Ok(addrs.collect::<Vec<_>>().into_iter())
                })
            }
            Self::Doh(resolver) => {
                let resolver = resolver.clone();
                Box::pin(async move {
                    let addrs = resolver.lookup(name.as_str()).await?;
                    Ok(addrs.into_iter())
                })
            }
        }
    }
}
