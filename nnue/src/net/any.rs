// SPDX-License-Identifier: GPL-3.0-or-later

//! A net of whichever width its header names, so a caller need not know the width to load one.

use std::sync::Arc;

use super::header::{MAGIC, OUTPUTS_AT, opening};
use super::{
    HEADER_LEN, HIDDEN, Inputs, LoadError, Network, Outputs, Provenance, WIDE, WIDER, payload_len,
};

/// One expression over the net of whichever width `$any` holds, so a width is one arm here and
/// not one in every method.
macro_rules! each_width {
    ($any:expr, |$net:ident| $body:expr) => {
        match $any {
            AnyNetwork::Narrow($net) => $body,
            AnyNetwork::Wide($net) => $body,
            AnyNetwork::Wider($net) => $body,
        }
    };
}

/// A net of any width this build reads, as its header names it, shared by every search that
/// scores with it.
#[derive(Clone)]
pub enum AnyNetwork {
    Narrow(Arc<Network<HIDDEN>>),
    Wide(Arc<Network<WIDE>>),
    Wider(Arc<Network<WIDER>>),
}

impl AnyNetwork {
    /// The width the header names picks the loader, once its magic and format are this build's.
    ///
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

    /// `from_bytes`, and a self-play provenance.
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

    /// The length of the file whose first bytes are `head`, from its header alone, so a foreign
    /// file is named as one before its length is weighed.
    ///
    /// # Errors
    ///
    /// `Magic`, `Format`, `Width`, `Inputs` or `Outputs` for a header this build does not read, and
    /// `Length` for one too short to name a width.
    pub fn file_len(head: &[u8]) -> Result<usize, LoadError> {
        let (inputs, outputs, hidden) = AnyNetwork::shape(head)?;
        Ok(HEADER_LEN + inputs.payload_len_with(outputs, hidden))
    }

    /// The input layout, the output layers and the width the header in `head` names, once its
    /// magic and format are this build's.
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

    /// The loader for the net a build ships: `None` for no bytes, else a self-play net or one
    /// naming `LEELA_MIX`, which play and the bench take and datagen does not.
    #[must_use]
    pub fn shipped(bytes: &[u8]) -> Option<Result<AnyNetwork, LoadError>> {
        (!bytes.is_empty()).then(|| AnyNetwork::load_shipped(bytes))
    }

    /// `shipped`'s answer at the width the header names.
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

    /// The output layers the header names, which every evaluation's bucket picks among.
    #[must_use]
    pub fn outputs(&self) -> Outputs {
        each_width!(self, |net| net.outputs())
    }

    /// The units a perspective, which the header names.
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
