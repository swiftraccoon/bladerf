//! Assemble decoder evidence in its stable field order after replay finishes.

use super::analyzers::Analyzer;
use super::{
    Protocol, Sensor, adsb_sweep, aprs_sweep, channel_sweep, dmr_raster, lora_sweep, lte_sweep,
    morse_sweep, nr_sweep, ook_sweep, rds_sweep, rs41_raster, sensor_sweep,
};
use anyhow::Result;
use serde::Serialize;
use std::sync::atomic::AtomicBool;

#[derive(Default, Serialize)]
pub(super) struct Reports<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    aprs: Option<aprs_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ais: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dmr: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dmr_raster: Option<dmr_raster::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dect: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    halow: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scm: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scm_plus: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adsb: Option<adsb_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    uat: Option<channel_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lora: Option<lora_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lte: Option<lte_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nr: Option<nr_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rds: Option<rds_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    morse: Option<morse_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ook: Option<ook_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    efergy: Option<sensor_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wh51: Option<sensor_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ws90: Option<sensor_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tpms: Option<sensor_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rs41: Option<sensor_sweep::Report<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rs41_raster: Option<rs41_raster::Report<'a>>,
}

impl<'a> Reports<'a> {
    pub(super) fn finish(plans: Vec<Analyzer<'a>>, stop: &AtomicBool) -> Result<Self> {
        let mut reports = Self::default();
        for analyzer in plans {
            // Shared replay exhausts each plan's input cursor. Other plans read their pending routes here.
            match analyzer {
                Analyzer::Aprs(plan) => reports.aprs = Some(plan.replay(stop)?),
                Analyzer::DmrRaster(plan) => reports.dmr_raster = Some(plan.replay(stop)?),
                Analyzer::Adsb(plan) => reports.adsb = Some(plan.replay(stop)?),
                Analyzer::Lora(plan) => reports.lora = Some(plan.replay(stop)?),
                Analyzer::Lte(plan) => reports.lte = Some(plan.replay(stop)?),
                Analyzer::Nr(plan) => reports.nr = Some(plan.replay(stop)?),
                Analyzer::Rds(plan) => reports.rds = Some(plan.replay(stop)?),
                Analyzer::Morse(plan) => reports.morse = Some(plan.replay(stop)?),
                Analyzer::Ook(plan) => reports.ook = Some(plan.replay(stop)?),
                Analyzer::Rs41Raster(plan) => reports.rs41_raster = Some(plan.replay(stop)?),
                Analyzer::Channels(kind, plan) => {
                    let slot = match kind {
                        Protocol::Ais => &mut reports.ais,
                        Protocol::Dmr => &mut reports.dmr,
                        Protocol::Dect => &mut reports.dect,
                        Protocol::Halow => &mut reports.halow,
                        Protocol::Scm => &mut reports.scm,
                        Protocol::ScmPlus => &mut reports.scm_plus,
                        Protocol::Uat => &mut reports.uat,
                    };
                    *slot = Some(plan.replay(stop)?);
                }
                Analyzer::Sensor(kind, plan) => {
                    let slot = match kind {
                        Sensor::Efergy => &mut reports.efergy,
                        Sensor::Wh51 => &mut reports.wh51,
                        Sensor::Ws90 => &mut reports.ws90,
                        Sensor::Tpms => &mut reports.tpms,
                        Sensor::Rs41 => &mut reports.rs41,
                    };
                    *slot = Some(plan.replay(stop)?);
                }
            }
        }
        Ok(reports)
    }

    pub(super) fn summarize(&self) {
        if let Some(aprs) = &self.aprs {
            println!("APRS validated {} AX.25 frames.", aprs.validated_frames());
        }
        if let Some(ais) = &self.ais {
            println!("Validated {} AIS frames.", ais.validated_frames());
        }
        if let Some(dmr) = &self.dmr {
            println!(
                "DMR validated {} Voice Link Control frames.",
                dmr.validated_frames()
            );
        }
        if let Some(dmr_raster) = &self.dmr_raster {
            println!(
                "Validated {} DMR raster frames.",
                dmr_raster.validated_frames()
            );
        }
        if let Some(dect) = &self.dect {
            println!(
                "DECT validated {} fixed-part identity frames.",
                dect.validated_frames()
            );
        }
        if let Some(halow) = &self.halow {
            println!(
                "Wi-Fi HaLow validated {} S1G beacons.",
                halow.validated_frames()
            );
        }
        if let Some(scm) = &self.scm {
            println!("SCM validated {} endpoint frames.", scm.validated_frames());
        }
        if let Some(scm_plus) = &self.scm_plus {
            println!(
                "SCM+ validated {} endpoint frames.",
                scm_plus.validated_frames()
            );
        }
        if let Some(adsb) = &self.adsb {
            println!(
                "ADS-B validated {} extended squitters.",
                adsb.validated_frames()
            );
        }
        if let Some(uat) = &self.uat {
            println!("Validated {} UAT airborne frames.", uat.validated_frames());
        }
        if let Some(lora) = &self.lora {
            println!("LoRa found {} preamble candidates.", lora.candidate_count);
        }
        if let Some(lte) = &self.lte {
            println!("LTE recorded {} cell reports.", lte.cell_reports);
            if let Some(count) = lte.pbch_cell_reports {
                println!("Validated public LTE broadcast information for {count} cell reports.");
            }
        }
        if let Some(nr) = &self.nr {
            println!("NR recorded {} repeated cell reports.", nr.cell_reports);
            if let Some(count) = nr.pbch_reports {
                println!("Validated {count} NR PBCH observations.");
            }
        }
        if let Some(rds) = &self.rds {
            println!("RDS validated {} broadcast groups.", rds.validated_groups());
        }
        if let Some(morse) = &self.morse {
            println!("Resolved {} Morse characters.", morse.resolved_characters());
        }
        if let Some(ook) = &self.ook {
            println!(
                "Observed {} OOK transmissions.",
                ook.observed_transmissions()
            );
        }
        for (name, report) in [
            ("Efergy", &self.efergy),
            ("WH51", &self.wh51),
            ("WS90", &self.ws90),
            ("TPMS", &self.tpms),
            ("RS41", &self.rs41),
        ] {
            if let Some(report) = report {
                println!("Validated {} {name} frames.", report.validated_frames());
            }
        }
        if let Some(rs41_raster) = &self.rs41_raster {
            println!(
                "Validated {} RS41 raster frames.",
                rs41_raster.validated_frames()
            );
        }
    }
}
