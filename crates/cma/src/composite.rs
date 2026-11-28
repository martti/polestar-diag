//! Composite DIDs: one read that returns many DIDs at once.
//!
//! Every ECU swept on a 2022 Polestar 2 (2026-11-21) has composite DIDs in
//! `0xEDB0..=0xEDFF` whose payload is a sequence of `DID (2 bytes) + data`
//! records, exactly as the member DIDs return them individually. The CEM's
//! four `0xEDCx` blocks hold 74 DIDs (the 12V system values among them),
//! VCU1's two hold 197, the OBC's three 35 and the BECM's three 28.
//!
//! The payload has no lengths, so splitting needs each member's length.
//! [`LAYOUTS`](crate::composite::LAYOUTS) lists them as found on our car; [`split`](crate::composite::split) checks every tag
//! and the total length against the layout and returns `None` on any
//! mismatch (another car or software version), so callers fall back to
//! reading the members one by one.

/// The layout of one composite DID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompositeLayout {
    /// ECU address.
    pub ecu: u16,
    /// The composite DID.
    pub did: u16,
    /// Member DIDs and their payload lengths, in order.
    pub parts: &'static [(u16, u16)],
}

impl CompositeLayout {
    /// Payload length of the whole composite.
    pub fn len(&self) -> usize {
        self.parts.iter().map(|&(_, l)| 2 + l as usize).sum()
    }

    /// Always false: a layout has at least one member.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Whether `did` is one of the members.
    pub fn contains(&self, did: u16) -> bool {
        self.parts.iter().any(|&(d, _)| d == did)
    }
}

/// Composite layouts seen on a 2022 Polestar 2 (generated from the
/// 2026-11-21 full sweeps of BECM, CEM, OBC and VCU1).
pub static LAYOUTS: &[CompositeLayout] = &[
    // BECM 0xEDC0: 24 DIDs
    CompositeLayout {
        ecu: 0x1635,
        did: 0xEDC0,
        parts: &[
            (0xD964, 22),
            (0xD979, 54),
            (0xD97A, 108),
            (0xDC4A, 22),
            (0xDC4B, 22),
            (0xDC4C, 22),
            (0xDC4D, 22),
            (0xDC4E, 22),
            (0xDC4F, 22),
            (0xDC50, 22),
            (0xDC51, 22),
            (0xDC52, 22),
            (0xDC53, 22),
            (0xDC54, 22),
            (0xDC55, 22),
            (0xDC56, 22),
            (0xDC57, 170),
            (0xDC5A, 170),
            (0xDC5B, 170),
            (0xDC5C, 170),
            (0xDC5D, 170),
            (0xDC77, 16),
            (0xDC78, 16),
            (0xDC79, 12),
        ],
    },
    // BECM 0xEDC1: 3 DIDs
    CompositeLayout {
        ecu: 0x1635,
        did: 0xEDC1,
        parts: &[(0xDA81, 2), (0xDA82, 2), (0x4895, 1)],
    },
    // BECM 0xEDC2: 1 DIDs
    CompositeLayout {
        ecu: 0x1635,
        did: 0xEDC2,
        parts: &[(0xDC68, 40)],
    },
    // OBC 0xEDC0: 15 DIDs
    CompositeLayout {
        ecu: 0x1634,
        did: 0xEDC0,
        parts: &[
            (0xEE10, 8),
            (0xEE11, 44),
            (0xEE13, 40),
            (0xEE14, 24),
            (0xEE15, 24),
            (0xEE17, 44),
            (0xEE18, 44),
            (0xEE1B, 52),
            (0xEE1C, 52),
            (0xEE1D, 52),
            (0xEE1E, 44),
            (0xEE2A, 2),
            (0xEE2C, 2),
            (0xEE2D, 2),
            (0xEE2E, 8),
        ],
    },
    // OBC 0xEDC1: 10 DIDs
    CompositeLayout {
        ecu: 0x1634,
        did: 0xEDC1,
        parts: &[
            (0xEE10, 8),
            (0xEE12, 40),
            (0xEE16, 44),
            (0xEE19, 44),
            (0xEE1A, 44),
            (0xEE1F, 28),
            (0xEE2B, 2),
            (0xEE2C, 2),
            (0xEE2D, 2),
            (0xEE2E, 8),
        ],
    },
    // OBC 0xEDC2: 10 DIDs
    CompositeLayout {
        ecu: 0x1634,
        did: 0xEDC2,
        parts: &[
            (0xEE20, 2),
            (0xEE21, 2),
            (0xEE22, 2),
            (0xEE23, 2),
            (0xEE24, 2),
            (0xEE25, 2),
            (0xEE26, 2),
            (0xEE27, 2),
            (0xEE28, 2),
            (0xEE29, 2),
        ],
    },
    // VCU1 0xEDC0: 47 DIDs
    CompositeLayout {
        ecu: 0x1602,
        did: 0xEDC0,
        parts: &[
            (0x0300, 4),
            (0x030A, 2),
            (0x030C, 2),
            (0x030D, 2),
            (0x030E, 2),
            (0x030F, 32),
            (0x0310, 2),
            (0x0311, 2),
            (0x0312, 2),
            (0x0313, 8),
            (0x0315, 40),
            (0x031A, 20),
            (0x031B, 20),
            (0x031D, 20),
            (0x031E, 24),
            (0x031F, 24),
            (0x0320, 24),
            (0x0322, 28),
            (0x0323, 28),
            (0x0328, 28),
            (0x0347, 8),
            (0x0348, 4),
            (0xEED8, 9),
            (0xEED9, 9),
            (0xEEDA, 9),
            (0xEEDB, 9),
            (0xEEDC, 1),
            (0xEEDD, 23),
            (0xEE77, 189),
            (0xEE78, 4),
            (0xEE79, 4),
            (0xEE80, 36),
            (0xEE81, 100),
            (0xEE82, 20),
            (0xEE83, 24),
            (0xEE84, 44),
            (0xEE85, 20),
            (0xEE86, 84),
            (0xEE87, 32),
            (0xEE88, 144),
            (0xEE94, 52),
            (0x465C, 2),
            (0x465D, 99),
            (0x465E, 99),
            (0x465F, 80),
            (0x4660, 80),
            (0x4665, 60),
        ],
    },
    // VCU1 0xEDC1: 150 DIDs
    CompositeLayout {
        ecu: 0x1602,
        did: 0xEDC1,
        parts: &[
            (0xBC00, 12),
            (0xBC01, 12),
            (0xBC02, 12),
            (0xBC03, 12),
            (0xBC04, 12),
            (0xBC05, 12),
            (0xBC06, 12),
            (0xBC07, 12),
            (0xBC08, 12),
            (0xBC09, 12),
            (0xBC0A, 12),
            (0xBC0B, 12),
            (0xBC0C, 12),
            (0xBC0D, 12),
            (0xBC0E, 12),
            (0xBC0F, 12),
            (0xBC10, 12),
            (0xBC11, 12),
            (0xBC12, 12),
            (0xBC13, 12),
            (0xBC14, 12),
            (0xBC15, 12),
            (0xBC16, 12),
            (0xBC17, 12),
            (0xBC18, 12),
            (0xBC19, 12),
            (0xBC1A, 12),
            (0xBC1B, 12),
            (0xBC1C, 12),
            (0xBC1D, 12),
            (0xBC1E, 12),
            (0xBC1F, 12),
            (0xBC20, 12),
            (0xBC21, 12),
            (0xBC22, 12),
            (0xBC23, 12),
            (0xBC24, 12),
            (0xBC25, 12),
            (0xBC26, 12),
            (0xBC27, 12),
            (0xBC28, 12),
            (0xBC29, 12),
            (0xBC2A, 12),
            (0xBC2B, 12),
            (0xBC2C, 12),
            (0xBC2D, 12),
            (0xBC2E, 12),
            (0xBC2F, 12),
            (0xBC30, 12),
            (0xBC31, 12),
            (0xBC32, 12),
            (0xBC33, 12),
            (0xBC34, 12),
            (0xBC35, 12),
            (0xBC36, 12),
            (0xBC37, 12),
            (0xBC38, 12),
            (0xBC39, 12),
            (0xBC3A, 12),
            (0xBC3B, 12),
            (0xBC3C, 12),
            (0xBC3D, 12),
            (0xBC3E, 12),
            (0xBC3F, 12),
            (0xBC40, 12),
            (0xBC41, 12),
            (0xBC42, 12),
            (0xBC43, 12),
            (0xBC44, 12),
            (0xBC45, 12),
            (0xBC46, 12),
            (0xBC47, 12),
            (0xBC48, 12),
            (0xBC49, 12),
            (0xBC4A, 12),
            (0xBC4B, 12),
            (0xBC4C, 12),
            (0xBC4D, 12),
            (0xBC4E, 12),
            (0xBC4F, 12),
            (0xBC50, 12),
            (0xBC51, 12),
            (0xBC52, 12),
            (0xBC53, 12),
            (0xBC54, 12),
            (0xBC55, 12),
            (0xBC56, 12),
            (0xBC57, 12),
            (0xBC58, 12),
            (0xBC59, 12),
            (0xBC5A, 12),
            (0xBC5B, 12),
            (0xBC5C, 12),
            (0xBC5D, 12),
            (0xBC5E, 12),
            (0xBC5F, 12),
            (0xBC60, 12),
            (0xBC61, 12),
            (0xBC62, 12),
            (0xBC63, 12),
            (0xBC64, 12),
            (0xBC65, 12),
            (0xBC66, 12),
            (0xBC67, 12),
            (0xBC68, 12),
            (0xBC69, 12),
            (0xBC6A, 12),
            (0xBC6B, 12),
            (0xBC6C, 12),
            (0xBC6D, 12),
            (0xBC6E, 12),
            (0xBC6F, 12),
            (0xBC70, 12),
            (0xBC71, 12),
            (0xBC72, 12),
            (0xBC73, 12),
            (0xBC74, 12),
            (0xBC75, 12),
            (0xBC76, 12),
            (0xBC77, 12),
            (0xBC78, 12),
            (0xBC79, 12),
            (0xBC7A, 12),
            (0xBC7B, 12),
            (0xBC7C, 12),
            (0xBC7D, 12),
            (0xBC7E, 12),
            (0xBC7F, 12),
            (0xBC80, 12),
            (0xBC81, 12),
            (0xBC82, 12),
            (0xBC83, 12),
            (0xBC84, 12),
            (0xBC85, 12),
            (0xBC86, 12),
            (0xBC87, 12),
            (0xBC88, 12),
            (0xBC89, 12),
            (0xBC8A, 12),
            (0xBC8B, 12),
            (0xBC8C, 12),
            (0xBC8D, 12),
            (0xBC8E, 12),
            (0xBC8F, 12),
            (0xBC90, 12),
            (0xBC91, 12),
            (0xBC92, 12),
            (0xBC93, 12),
            (0xBC94, 12),
            (0xBC95, 12),
        ],
    },
    // CEM 0xEDB0: 2 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDB0,
        parts: &[(0xF13B, 225), (0xF13C, 129)],
    },
    // CEM 0xEDB1: 6 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDB1,
        parts: &[
            (0xF13D, 15),
            (0xF130, 50),
            (0xF13A, 50),
            (0xF131, 50),
            (0xF132, 29),
            (0xF13E, 99),
        ],
    },
    // CEM 0xEDC0: 18 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDC0,
        parts: &[
            (0x40E4, 22),
            (0x41CE, 1),
            (0x40D7, 20),
            (0x40CD, 2),
            (0x417D, 1),
            (0x402A, 1),
            (0x4148, 4),
            (0x4187, 2),
            (0x42CF, 5),
            (0x42CD, 20),
            (0x413E, 30),
            (0x4140, 18),
            (0x413F, 20),
            (0x4142, 20),
            (0x40C5, 1),
            (0x40E5, 1),
            (0x4111, 1),
            (0x4347, 1),
        ],
    },
    // CEM 0xEDC1: 17 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDC1,
        parts: &[
            (0x4027, 2),
            (0x426F, 2),
            (0x414B, 26),
            (0x40CC, 1),
            (0x4025, 2),
            (0x40C6, 1),
            (0x40C7, 2),
            (0x40D5, 1),
            (0x40D3, 1),
            (0x42D0, 12),
            (0x42D1, 22),
            (0x42D3, 10),
            (0x40CA, 2),
            (0x42D5, 5),
            (0x433E, 20),
            (0x433F, 20),
            (0x40A2, 12),
        ],
    },
    // CEM 0xEDC2: 21 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDC2,
        parts: &[
            (0x4094, 12),
            (0x40CE, 2),
            (0x40D0, 2),
            (0x40CF, 2),
            (0x417E, 1),
            (0x40D4, 1),
            (0x42D2, 22),
            (0x42E3, 2),
            (0x42E4, 2),
            (0x411C, 12),
            (0x43CC, 77),
            (0x43DC, 20),
            (0x4447, 1),
            (0xEE58, 1),
            (0xEE59, 1),
            (0x40E8, 1),
            (0x40EF, 280),
            (0x40F0, 280),
            (0x4261, 30),
            (0x4262, 50),
            (0x4105, 6),
        ],
    },
    // CEM 0xEDC3: 18 DIDs
    CompositeLayout {
        ecu: 0x1A01,
        did: 0xEDC3,
        parts: &[
            (0x40FC, 3),
            (0xDD00, 4),
            (0x417C, 2),
            (0x41A7, 1),
            (0x4028, 2),
            (0x4026, 2),
            (0x4281, 2),
            (0x4114, 18),
            (0x4113, 7),
            (0x4115, 24),
            (0x4116, 2),
            (0x4191, 28),
            (0x439E, 10),
            (0x4141, 20),
            (0x42D4, 20),
            (0x43DD, 17),
            (0x43CD, 104),
            (0x43DB, 14),
        ],
    },
];

/// The composites known for `ecu`.
pub fn for_ecu(ecu: u16) -> impl Iterator<Item = &'static CompositeLayout> {
    LAYOUTS.iter().filter(move |l| l.ecu == ecu)
}

/// Split a composite payload into `(member DID, data)` pairs, or `None` if
/// it doesn't match `layout` exactly (wrong tag, length or total size).
pub fn split<'a>(layout: &CompositeLayout, data: &'a [u8]) -> Option<Vec<(u16, &'a [u8])>> {
    if data.len() != layout.len() {
        return None;
    }
    let mut out = Vec::with_capacity(layout.parts.len());
    let mut i = 0;
    for &(did, len) in layout.parts {
        let len = len as usize;
        if data[i..i + 2] != did.to_be_bytes() {
            return None;
        }
        out.push((did, &data[i + 2..i + 2 + len]));
        i += 2 + len;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_are_consistent() {
        for l in LAYOUTS {
            assert!(!l.is_empty());
            assert!((0xEDB0..=0xEDFF).contains(&l.did), "0x{:04X}", l.did);
            assert!(!l.contains(l.did));
        }
        // CEM 12V values used by the battery tab are in a composite.
        let cem: Vec<_> = for_ecu(0x1A01).collect();
        for did in [0x4025, 0x4028, 0x40D7, 0x414B] {
            assert!(cem.iter().any(|l| l.contains(did)), "0x{did:04X}");
        }
    }

    #[test]
    fn splits_a_matching_payload_and_rejects_others() {
        // BECM 0xEDC1 = DA81 (2) + DA82 (2) + 4895 (1), from our car.
        let layout = for_ecu(0x1635).find(|l| l.did == 0xEDC1).unwrap();
        let data = [
            0xDA, 0x81, 0x2E, 0x70, 0xDA, 0x82, 0x27, 0xCE, 0x48, 0x95, 0x55,
        ];
        let parts = split(layout, &data).unwrap();
        assert_eq!(
            parts,
            vec![
                (0xDA81, &[0x2E, 0x70][..]),
                (0xDA82, &[0x27, 0xCE][..]),
                (0x4895, &[0x55][..])
            ]
        );
        let mut wrong_tag = data;
        wrong_tag[4] = 0xDB;
        assert_eq!(split(layout, &wrong_tag), None);
        assert_eq!(split(layout, &data[..10]), None);
    }
}
