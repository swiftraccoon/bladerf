//! Ordered GHDL simulation and synthesis stages for a single bounded run.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, ensure};

use super::{
    CASES, Case, CaseSummary, PROFILE2_GOLDEN_WORDS, Pattern, StageSummary, args,
    compare_profile2_transport, compare_transport, compare_vectors, new_file, run_ghdl,
    write_vectors,
};

pub(super) struct Suite<'a> {
    pub(super) workspace: &'a Path,
    pub(super) sources: &'a Path,
    pub(super) work: &'a Path,
    pub(super) output: &'a Path,
    pub(super) deadline: Instant,
    pub(super) stop: &'a AtomicBool,
    pub(super) completed: Vec<StageSummary>,
}

impl Suite<'_> {
    pub(super) fn command(&mut self, name: &str, args: &[OsString]) -> Result<()> {
        self.stage(name, args, false)
    }

    fn netlist(&mut self, name: &str, args: &[OsString]) -> Result<()> {
        self.stage(name, args, true)
    }

    fn stage(&mut self, name: &str, args: &[OsString], netlist: bool) -> Result<()> {
        self.completed.push(run_ghdl(
            name,
            args,
            self.work,
            self.output,
            self.deadline,
            self.stop,
            netlist,
        )?);
        Ok(())
    }
    pub(super) fn registers(&mut self, altera_mf_work: &Path) -> Result<()> {
        let mut altera_mf_work_arg = OsString::from("--workdir=");
        altera_mf_work_arg.push(altera_mf_work);
        self.command(
            "analyze-wishbone-fifo-model",
            &[
                "-a".into(),
                "--std=08".into(),
                "--work=altera_mf".into(),
                altera_mf_work_arg,
                self.sources
                    .join("rf_wishbone_dcfifo_model.vhd")
                    .into_os_string(),
            ],
        )?;
        let mut altera_mf_path = OsString::from("-P");
        altera_mf_path.push(altera_mf_work);
        self.command(
            "analyze-wishbone-master-contract",
            &[
                "-a".into(),
                "--std=08".into(),
                altera_mf_path.clone(),
                self.workspace
                    .join(
                        "repos/bladeRF/hdl/fpga/ip/nuand/wishbone_master/vhdl/wishbone_master.vhd",
                    )
                    .into_os_string(),
                self.sources
                    .join("rf_wishbone_master_contract_tb.vhd")
                    .into_os_string(),
            ],
        )?;
        self.command(
            "elaborate-wishbone-master-contract",
            &[
                "-e".into(),
                "--std=08".into(),
                altera_mf_path.clone(),
                "rf_wishbone_master_contract_tb".into(),
            ],
        )?;
        self.command(
            "simulate-wishbone-master-contract",
            &[
                "-r".into(),
                "--std=08".into(),
                altera_mf_path.clone(),
                "rf_wishbone_master_contract_tb".into(),
                "--assert-level=error".into(),
            ],
        )?;
        let mut profile2_analysis = args(&["-a", "--std=08"]);
        for name in [
            "rf_observatory_p.vhd",
            "rf_profile2_p.vhd",
            "rf_profile2_wb_registers.vhd",
            "rf_profile2_wb_registers_tb.vhd",
            "rf_profile2_wishbone_integration_tb.vhd",
        ] {
            profile2_analysis.push(self.sources.join(name).into_os_string());
        }
        profile2_analysis.insert(2, altera_mf_path.clone());
        self.command("analyze-profile2-registers", &profile2_analysis)?;
        for (elaborate_name, simulate_name, entity) in [
            (
                "elaborate-profile2-registers",
                "simulate-profile2-registers",
                "rf_profile2_wb_registers_tb",
            ),
            (
                "elaborate-profile2-wishbone-integration",
                "simulate-profile2-wishbone-integration",
                "rf_profile2_wishbone_integration_tb",
            ),
        ] {
            self.command(
                elaborate_name,
                &[
                    "-e".into(),
                    "--std=08".into(),
                    altera_mf_path.clone(),
                    entity.into(),
                ],
            )?;
            self.command(
                simulate_name,
                &[
                    "-r".into(),
                    "--std=08".into(),
                    altera_mf_path.clone(),
                    entity.into(),
                    "--assert-level=error".into(),
                ],
            )?;
        }
        self.netlist(
            "synthesize-profile2-registers",
            &args(&["--synth", "--std=08", "rf_profile2_wb_registers"]),
        )?;
        Ok(())
    }

    pub(super) fn control(&mut self) -> Result<()> {
        let mut profile2_control_analysis = args(&["-a", "--std=08", "-frelaxed-rules"]);
        for source in [
            self.workspace
                .join("repos/bladeRF/hdl/fpga/ip/nuand/synthesis/synchronizer.vhd"),
            self.sources.join("rf_profile2_control_cdc.vhd"),
            self.sources.join("rf_profile2_control_cdc_tb.vhd"),
            self.sources.join("rf_profile2_control_path_tb.vhd"),
        ] {
            profile2_control_analysis.push(source.into_os_string());
        }
        self.command("analyze-profile2-control-cdc", &profile2_control_analysis)?;
        for (elaborate_name, simulate_name, entity) in [
            (
                "elaborate-profile2-control-cdc",
                "simulate-profile2-control-cdc",
                "rf_profile2_control_cdc_tb",
            ),
            (
                "elaborate-profile2-control-path",
                "simulate-profile2-control-path",
                "rf_profile2_control_path_tb",
            ),
        ] {
            self.command(
                elaborate_name,
                &args(&["-e", "--std=08", "-frelaxed-rules", entity]),
            )?;
            self.command(
                simulate_name,
                &args(&[
                    "-r",
                    "--std=08",
                    "-frelaxed-rules",
                    entity,
                    "--assert-level=error",
                ]),
            )?;
        }
        for (stage_name, control_half_period_ps, rx_half_period_ps, rx_phase_ps) in [
            ("simulate-profile2-control-cdc-rx-fast", 8500, 4000, 700),
            ("simulate-profile2-control-cdc-near-rate", 5000, 5100, 1150),
        ] {
            let mut command = args(&[
                "-r",
                "--std=08",
                "-frelaxed-rules",
                "rf_profile2_control_cdc_tb",
            ]);
            command.push(format!("-gG_CONTROL_HALF_PERIOD_PS={control_half_period_ps}").into());
            command.push(format!("-gG_RX_HALF_PERIOD_PS={rx_half_period_ps}").into());
            command.push(format!("-gG_RX_PHASE_PS={rx_phase_ps}").into());
            command.push("--assert-level=error".into());
            self.command(stage_name, &command)?;
        }
        self.netlist(
            "synthesize-profile2-control-cdc",
            &args(&[
                "--synth",
                "--std=08",
                "-frelaxed-rules",
                "rf_profile2_control_cdc",
            ]),
        )?;
        Ok(())
    }

    pub(super) fn channel_bank(&mut self) -> Result<Vec<CaseSummary>> {
        let mut analyze = args(&["-a", "--std=08"]);
        for name in [
            "rf_observatory_p.vhd",
            "rf_channel_bank.vhd",
            "rf_channel_bank_tb.vhd",
            "rf_channel_bank_pipeline_tb.vhd",
            "rf_channel_framer.vhd",
            "rf_channel_framer_tb.vhd",
            "rf_channel_framer_contract_tb.vhd",
        ] {
            analyze.push(self.sources.join(name).into_os_string());
        }
        self.command("analyze", &analyze)?;
        self.command(
            "elaborate",
            &args(&["-e", "--std=08", "rf_channel_bank_tb"]),
        )?;
        let mut summaries = Vec::new();
        for case in CASES {
            ensure!(
                !self.stop.load(Ordering::Relaxed) && Instant::now() < self.deadline,
                "verification cancelled or timed out while generating vectors"
            );
            let summary = write_vectors(case, self.output)?;
            let actual = self.output.join(format!("{}.actual.txt", case.name));
            // The bench opens write_mode; pre-create our empty destination so its
            // permissions remain private and pre-existing destinations are refused.
            drop(new_file(&actual)?);
            let mut command = args(&["-r", "--std=08", "rf_channel_bank_tb"]);
            command.push(format!("-gG_INPUT_FILE=../{}.input.txt", case.name).into());
            command.push(format!("-gG_OUTPUT_FILE=../{}.actual.txt", case.name).into());
            command.push("--assert-level=error".into());
            self.command(case.name, &command)?;
            compare_vectors(
                &self.output.join(format!("{}.expected.txt", case.name)),
                &actual,
                summary.output_frames,
            )
            .with_context(|| format!("compare {}", case.name))?;
            summaries.push(summary);
        }
        self.command(
            "elaborate-pipeline-contract",
            &args(&["-e", "--std=08", "rf_channel_bank_pipeline_tb"]),
        )?;
        self.command(
            "simulate-pipeline-contract",
            &args(&[
                "-r",
                "--std=08",
                "rf_channel_bank_pipeline_tb",
                "--assert-level=error",
            ]),
        )?;
        Ok(summaries)
    }

    pub(super) fn profile1_transport(&mut self) -> Result<(CaseSummary, usize)> {
        let transport_case = Case {
            name: "framed-q11",
            words: crate::transport::PROFILE_WORDS,
            samples: 6003,
            pattern: Pattern::NativeQ11,
        };
        let transport_summary = write_vectors(transport_case, self.output)?;
        let actual = self.output.join("framed-q11.actual.txt");
        drop(new_file(&actual)?);
        self.command(
            "elaborate-framer",
            &args(&["-e", "--std=08", "rf_channel_framer_tb"]),
        )?;
        self.command(
            "simulate-framer",
            &args(&[
                "-r",
                "--std=08",
                "rf_channel_framer_tb",
                "-gG_INPUT_FILE=../framed-q11.input.txt",
                "-gG_OUTPUT_FILE=../framed-q11.actual.txt",
                "--assert-level=error",
            ]),
        )?;
        let transport_records = compare_transport(
            transport_case,
            &actual,
            &self.output.join("framed-q11.sc16"),
        )?;

        self.command(
            "elaborate-contract",
            &args(&["-e", "--std=08", "rf_channel_framer_contract_tb"]),
        )?;
        self.command(
            "simulate-contract",
            &args(&[
                "-r",
                "--std=08",
                "rf_channel_framer_contract_tb",
                "--assert-level=error",
            ]),
        )?;
        Ok((transport_summary, transport_records))
    }

    pub(super) fn profile2_transport(&mut self) -> Result<(CaseSummary, usize)> {
        let mut profile2_framer_analysis = args(&["-a", "--std=08"]);
        for name in [
            "rf_profile2_framer.vhd",
            "rf_profile2_framer_tb.vhd",
            "rf_profile2_framer_contract_tb.vhd",
        ] {
            profile2_framer_analysis.push(self.sources.join(name).into_os_string());
        }
        self.command("analyze-profile2-framer", &profile2_framer_analysis)?;
        let profile2_transport_case = Case {
            name: "profile2-framed-q11",
            words: PROFILE2_GOLDEN_WORDS,
            samples: 6003,
            pattern: Pattern::NativeQ11,
        };
        let profile2_transport_summary = write_vectors(profile2_transport_case, self.output)?;
        let profile2_actual = self.output.join("profile2-framed-q11.actual.txt");
        drop(new_file(&profile2_actual)?);
        self.command(
            "elaborate-profile2-framer",
            &args(&["-e", "--std=08", "rf_profile2_framer_tb"]),
        )?;
        self.command(
            "simulate-profile2-framer",
            &args(&[
                "-r",
                "--std=08",
                "rf_profile2_framer_tb",
                "-gG_INPUT_FILE=../profile2-framed-q11.input.txt",
                "-gG_OUTPUT_FILE=../profile2-framed-q11.actual.txt",
                "--assert-level=error",
            ]),
        )?;
        let profile2_transport_records = compare_profile2_transport(
            profile2_transport_case,
            &profile2_actual,
            &self.output.join("profile2-framed-q11.sc16"),
        )?;

        self.command(
            "elaborate-profile2-framer-contract",
            &args(&["-e", "--std=08", "rf_profile2_framer_contract_tb"]),
        )?;
        self.command(
            "simulate-profile2-framer-contract",
            &args(&[
                "-r",
                "--std=08",
                "rf_profile2_framer_contract_tb",
                "--assert-level=error",
            ]),
        )?;
        Ok((profile2_transport_summary, profile2_transport_records))
    }

    pub(super) fn integration(&mut self) -> Result<()> {
        let mut profile2_integration_analysis = args(&["-a", "--std=08", "-frelaxed-rules"]);
        for name in [
            // rf_observatory_p is deliberately reanalyzed with the numerical core
            // after the earlier control tests, so refresh its dependent control
            // entities before binding the complete wrapper.
            "rf_profile2_wb_registers.vhd",
            "rf_profile2_control_cdc.vhd",
            "rf_profile2_init_reset.vhd",
            "rf_profile2_init_reset_tb.vhd",
            "rf_profile2_slot_packer.vhd",
            "rf_profile2_slot_packer_tb.vhd",
            "rf_profile2_integration.vhd",
            "rf_profile2_integration_tb.vhd",
        ] {
            profile2_integration_analysis.push(self.sources.join(name).into_os_string());
        }
        self.command(
            "analyze-profile2-integration",
            &profile2_integration_analysis,
        )?;
        for (elaborate_name, simulate_name, entity) in [
            (
                "elaborate-profile2-init-reset",
                "simulate-profile2-init-reset",
                "rf_profile2_init_reset_tb",
            ),
            (
                "elaborate-profile2-slot-packer",
                "simulate-profile2-slot-packer",
                "rf_profile2_slot_packer_tb",
            ),
            (
                "elaborate-profile2-integration",
                "simulate-profile2-integration",
                "rf_profile2_integration_tb",
            ),
        ] {
            self.command(
                elaborate_name,
                &args(&["-e", "--std=08", "-frelaxed-rules", entity]),
            )?;
            self.command(
                simulate_name,
                &args(&[
                    "-r",
                    "--std=08",
                    "-frelaxed-rules",
                    entity,
                    "--assert-level=error",
                ]),
            )?;
        }
        Ok(())
    }

    pub(super) fn fifo_and_trigger(&mut self) -> Result<()> {
        let mut vendor_analysis = args(&["-a", "--std=08", "-frelaxed-rules"]);
        for source in [
            "hdl/fpga/ip/nuand/synthesis/fifo_readwrite_p.vhd",
            "hdl/fpga/platforms/common/bladerf/vhdl/fx3_gpif_p.vhd",
            "hdl/fpga/ip/nuand/synthesis/fifo_writer.vhd",
        ] {
            vendor_analysis.push(
                self.workspace
                    .join("repos/bladeRF")
                    .join(source)
                    .into_os_string(),
            );
        }
        vendor_analysis.push(self.sources.join("rf_channel_fifo_tb.vhd").into_os_string());
        self.command("analyze-native-fifo", &vendor_analysis)?;
        self.command(
            "elaborate-native-fifo",
            &args(&["-e", "--std=08", "-frelaxed-rules", "rf_channel_fifo_tb"]),
        )?;
        self.command(
            "simulate-native-fifo",
            &args(&[
                "-r",
                "--std=08",
                "-frelaxed-rules",
                "rf_channel_fifo_tb",
                "--assert-level=error",
            ]),
        )?;
        self.command(
            "analyze-trigger-diagnostic",
            &[
                "-a".into(),
                "--std=08".into(),
                self.sources
                    .join("rf_channel_trigger_cdc_tb.vhd")
                    .into_os_string(),
            ],
        )?;
        self.command(
            "elaborate-trigger-diagnostic",
            &args(&[
                "-e",
                "--std=08",
                "-frelaxed-rules",
                "rf_channel_trigger_cdc_tb",
            ]),
        )?;
        self.command(
            "simulate-trigger-diagnostic",
            &args(&[
                "-r",
                "--std=08",
                "-frelaxed-rules",
                "rf_channel_trigger_cdc_tb",
                "--assert-level=error",
            ]),
        )?;
        Ok(())
    }

    pub(super) fn synthesis(&mut self) -> Result<()> {
        self.netlist(
            "synthesize",
            &args(&["--synth", "--std=08", "rf_channel_bank"]),
        )?;
        self.netlist(
            "synthesize-framer",
            &args(&["--synth", "--std=08", "rf_channel_framer"]),
        )?;
        self.netlist(
            "synthesize-profile2-framer",
            &args(&["--synth", "--std=08", "rf_profile2_framer"]),
        )?;
        for (stage_name, entity) in [
            ("synthesize-profile2-init-reset", "rf_profile2_init_reset"),
            ("synthesize-profile2-slot-packer", "rf_profile2_slot_packer"),
            ("synthesize-profile2-integration", "rf_profile2_integration"),
        ] {
            self.netlist(
                stage_name,
                &args(&["--synth", "--std=08", "-frelaxed-rules", entity]),
            )?;
        }
        ensure!(
            fs::metadata(self.output.join("synthesize.netlist.vhd"))?.len() > 0
                && fs::metadata(self.output.join("synthesize-framer.netlist.vhd"))?.len() > 0,
            "GHDL emitted an empty generic synthesis netlist"
        );
        ensure!(
            fs::metadata(
                self.output
                    .join("synthesize-profile2-registers.netlist.vhd")
            )?
            .len()
                > 0,
            "GHDL emitted an empty profile-2 register netlist"
        );
        ensure!(
            fs::metadata(
                self.output
                    .join("synthesize-profile2-control-cdc.netlist.vhd")
            )?
            .len()
                > 0,
            "GHDL emitted an empty profile-2 control CDC netlist"
        );
        ensure!(
            fs::metadata(self.output.join("synthesize-profile2-framer.netlist.vhd"))?.len() > 0,
            "GHDL emitted an empty profile-2 framer netlist"
        );
        for name in ["init-reset", "slot-packer", "integration"] {
            ensure!(
                fs::metadata(
                    self.output
                        .join(format!("synthesize-profile2-{name}.netlist.vhd"))
                )?
                .len()
                    > 0,
                "GHDL emitted an empty profile-2 {name} netlist"
            );
        }
        Ok(())
    }
}
