// SPDX-License-Identifier: GPL-3.0-or-later

//! A net whose width is known only from its header, so that a caller can load one of any width.

use std::sync::Arc;

use super::header::{MAGIC, OUTPUTS_AT, opening};
use super::{
    HEADER_LEN, HIDDEN, Inputs, LoadError, Network, Outputs, Provenance, WIDE, WIDER, payload_len,
};

/// Runs one expression on the net at whichever width it has. The loaders and `hidden` name the
/// widths themselves, so a new width must be added there as well as here.
macro_rules! each_width {
    ($any:expr, |$net:ident| $body:expr) => {
        match $any {
            AnyNetwork::Narrow($net) => $body,
            AnyNetwork::Wide($net) => $body,
            AnyNetwork::Wider($net) => $body,
        }
    };
}

/// Behind an `Arc`, so that every search thread scores with one copy of the weights.
#[derive(Clone)]
pub enum AnyNetwork {
    Narrow(Arc<Network<HIDDEN>>),
    Wide(Arc<Network<WIDE>>),
    Wider(Arc<Network<WIDER>>),
}

impl AnyNetwork {
    /// # Errors
    ///
    /// As `file_len`, then as `Network::load`.
    pub fn from_bytes(bytes: &[u8]) -> Result<AnyNetwork, LoadError> {
        Ok(match AnyNetwork::shape(bytes)?.2 {
            WIDER => Network::<WIDER>::load(bytes)?.into(),
            WIDE => Network::<WIDE>::load(bytes)?.into(),
            _ => Network::<HIDDEN>::load(bytes)?.into(),
        })
    }

    /// As `Network::for_datagen`, at the width the header names.
    ///
    /// # Errors
    ///
    /// As `from_bytes`, `LoadError::Canary` and `LoadError::NotSelfPlay`.
    pub fn for_datagen(bytes: &[u8]) -> Result<AnyNetwork, LoadError> {
        Ok(match AnyNetwork::shape(bytes)?.2 {
            WIDER => Network::<WIDER>::load_for_datagen(bytes)?.into(),
            WIDE => Network::<WIDE>::load_for_datagen(bytes)?.into(),
            _ => Network::<HIDDEN>::load_for_datagen(bytes)?.into(),
        })
    }

    /// The length the whole file must have, worked out from the header in `head`. The header is
    /// checked first, so a file that is not a net is refused as one and not for its length.
    ///
    /// # Errors
    ///
    /// `Magic`, `Format`, `Width`, `Inputs` or `Outputs` for a header this build does not read, and
    /// `Length` where `head` begins as a net does but ends before its header does.
    pub fn file_len(head: &[u8]) -> Result<usize, LoadError> {
        let (inputs, outputs, hidden) = AnyNetwork::shape(head)?;
        Ok(HEADER_LEN + inputs.payload_len_with(outputs, hidden))
    }

    fn shape(head: &[u8]) -> Result<(Inputs, Outputs, usize), LoadError> {
        if !head.starts_with(&MAGIC) {
            return Err(LoadError::Magic);
        }
        let Some(h) = head.first_chunk::<HEADER_LEN>() else {
            return Err(LoadError::Length {
                want: HEADER_LEN + payload_len(HIDDEN),
                got: head.len(),
            });
        };
        let (width, layout) = opening(h)?;
        let hidden @ (WIDER | WIDE | HIDDEN) = usize::from(width) else {
            return Err(LoadError::Width(width));
        };
        let inputs = Inputs::named(layout).ok_or(LoadError::Inputs(layout))?;
        let byte = h[OUTPUTS_AT];
        let outputs = Outputs::named(byte).ok_or(LoadError::Outputs(byte))?;
        Ok((inputs, outputs, hidden))
    }

    /// As `Network::shipped`, at the width the header names.
    #[must_use]
    pub fn shipped(bytes: &[u8]) -> Option<Result<AnyNetwork, LoadError>> {
        (!bytes.is_empty()).then(|| AnyNetwork::load_shipped(bytes))
    }

    fn load_shipped(bytes: &[u8]) -> Result<AnyNetwork, LoadError> {
        Ok(match AnyNetwork::shape(bytes)?.2 {
            WIDER => Network::<WIDER>::load_shipped(bytes)?.into(),
            WIDE => Network::<WIDE>::load_shipped(bytes)?.into(),
            _ => Network::<HIDDEN>::load_shipped(bytes)?.into(),
        })
    }

    #[must_use]
    pub fn provenance(&self) -> &Provenance {
        each_width!(self, |net| net.provenance())
    }

    #[must_use]
    pub fn trainer(&self) -> String {
        each_width!(self, |net| net.trainer())
    }

    #[must_use]
    pub fn manifest(&self) -> [u8; 32] {
        each_width!(self, |net| net.manifest())
    }

    #[must_use]
    pub fn outputs(&self) -> Outputs {
        each_width!(self, |net| net.outputs())
    }

    /// The net's width: how many sums it keeps for each perspective.
    #[must_use]
    pub fn hidden(&self) -> usize {
        match self {
            AnyNetwork::Narrow(_) => HIDDEN,
            AnyNetwork::Wide(_) => WIDE,
            AnyNetwork::Wider(_) => WIDER,
        }
    }

    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        each_width!(self, |net| net.to_bytes())
    }
}

impl From<Network<HIDDEN>> for AnyNetwork {
    fn from(net: Network<HIDDEN>) -> AnyNetwork {
        AnyNetwork::Narrow(Arc::new(net))
    }
}

impl From<Network<WIDE>> for AnyNetwork {
    fn from(net: Network<WIDE>) -> AnyNetwork {
        AnyNetwork::Wide(Arc::new(net))
    }
}

impl From<Arc<Network<HIDDEN>>> for AnyNetwork {
    fn from(net: Arc<Network<HIDDEN>>) -> AnyNetwork {
        AnyNetwork::Narrow(net)
    }
}

impl From<Arc<Network<WIDE>>> for AnyNetwork {
    fn from(net: Arc<Network<WIDE>>) -> AnyNetwork {
        AnyNetwork::Wide(net)
    }
}

impl From<Network<WIDER>> for AnyNetwork {
    fn from(net: Network<WIDER>) -> AnyNetwork {
        AnyNetwork::Wider(Arc::new(net))
    }
}

impl From<Arc<Network<WIDER>>> for AnyNetwork {
    fn from(net: Arc<Network<WIDER>>) -> AnyNetwork {
        AnyNetwork::Wider(net)
    }
}
