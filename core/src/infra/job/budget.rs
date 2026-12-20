//! # Background work budgets
//!
//! Pace work at safe batch boundaries so sleeps never hold a write transaction.
//! Each executor owns its clock. Slow searches signal pressure across libraries.

use std::{
	sync::Mutex,
	time::{Duration, Instant},
};

use super::{context::JobContext, error::JobResult};

static FOREGROUND: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn record_foreground() {
	*FOREGROUND.lock().unwrap() = Some(Instant::now());
}

static SLOW_SEARCH: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn record_search(elapsed: Duration) {
	if elapsed >= Duration::from_millis(150) {
		*SLOW_SEARCH.lock().unwrap() = Some(Instant::now());
	}
}

#[derive(Default, Clone, Copy)]
struct Pressure {
	memory: bool,
	hot: bool,
	battery: bool,
}

impl Pressure {
	fn update(&mut self, available: Option<u64>, margin: Option<f32>, battery: bool) {
		if let Some(mib) = available {
			self.memory = mib < if self.memory { 2048 } else { 1024 };
		}
		if let Some(degrees) = margin {
			self.hot = degrees <= if self.hot { 12.0 } else { 5.0 };
		}
		self.battery = battery;
	}

	fn ratio(self, slow: bool, interactive: bool) -> u32 {
		if self.battery && interactive {
			23
		} else if self.battery {
			15
		} else if self.hot || self.memory {
			3
		} else if slow {
			1
		} else {
			0
		}
	}

	fn refresh(mut self) -> Self {
		let battery = on_battery();
		#[cfg(debug_assertions)]
		let battery =
			battery || std::env::var("WINGDRIVE_BENCH_PRESSURE").as_deref() == Ok("battery");
		// No other signal can raise the battery delay. Avoid polling every sensor
		// until external power returns, then sample before raising concurrency.
		if battery {
			self.battery = true;
			return self;
		}
		let memory = sysinfo::System::new().ok().map(|mut system| {
			system.refresh_memory();
			system.available_memory() / 1024 / 1024
		});
		let margin = sysinfo::Components::new_with_refreshed_list()
			.ok()
			.and_then(|components| {
				components
					.iter()
					.filter_map(|sensor| {
						let critical = sensor.critical()?;
						(critical > 0.).then_some(critical - sensor.temperature()?)
					})
					.reduce(f32::min)
			});
		self.update(memory, margin, battery);
		// Exercise full daemon scheduling without draining the host battery.
		#[cfg(debug_assertions)]
		match std::env::var("WINGDRIVE_BENCH_PRESSURE").as_deref() {
			Ok("memory") => self.memory = true,
			Ok("thermal") => self.hot = true,
			_ => {}
		}
		self
	}
}

#[cfg(target_os = "linux")]
fn on_battery() -> bool {
	std::fs::read_dir("/sys/class/power_supply")
		.into_iter()
		.flatten()
		.flatten()
		.any(|supply| {
			let path = supply.path();
			std::fs::read_to_string(path.join("type")).is_ok_and(|s| s.trim() == "Battery")
				&& !std::fs::read_to_string(path.join("scope")).is_ok_and(|s| s.trim() == "Device")
				&& std::fs::read_to_string(path.join("status"))
					.is_ok_and(|s| s.trim() == "Discharging")
		})
}

#[cfg(target_os = "windows")]
fn on_battery() -> bool {
	use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
	let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
	unsafe { GetSystemPowerStatus(&mut status) != 0 && status.ACLineStatus == 0 }
}

#[cfg(target_os = "macos")]
fn on_battery() -> bool {
	std::process::Command::new("/usr/bin/pmset")
		.arg("-g")
		.arg("batt")
		.output()
		.is_ok_and(|o| {
			o.status.success()
				&& String::from_utf8_lossy(&o.stdout)
					.lines()
					.next()
					.is_some_and(|line| line.contains("Battery Power"))
		})
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn on_battery() -> bool {
	false
}

#[derive(Clone, Copy)]
pub(crate) struct Budget {
	last: Instant,
	sampled: Instant,
	pressure: Pressure,
}

tokio::task_local! {
	pub(crate) static CURRENT: std::cell::Cell<Budget>;
}

impl Budget {
	pub(crate) async fn start() -> std::cell::Cell<Self> {
		let pressure = tokio::task::spawn_blocking(|| Pressure::default().refresh())
			.await
			.unwrap_or_default();
		let now = Instant::now();
		std::cell::Cell::new(Self {
			last: now,
			sampled: now,
			pressure,
		})
	}
}

pub(crate) async fn pace(ctx: &JobContext<'_>) -> JobResult<bool> {
	ctx.check_interrupt().await?;
	let Ok(mut budget) = CURRENT.try_with(std::cell::Cell::get) else {
		return Ok(false);
	};
	if budget.sampled.elapsed() >= Duration::from_secs(2) {
		let pressure = budget.pressure;
		budget.pressure = tokio::task::spawn_blocking(move || pressure.refresh())
			.await
			.unwrap_or_default();
		budget.sampled = Instant::now();
	}
	let slow = SLOW_SEARCH
		.lock()
		.unwrap()
		.is_some_and(|at| at.elapsed() < Duration::from_secs(5));
	let interactive = FOREGROUND
		.lock()
		.unwrap()
		.is_some_and(|at| at.elapsed() < Duration::from_secs(5));
	let ratio = budget.pressure.ratio(slow, interactive);
	let mut delay =
		(budget.last.elapsed().min(Duration::from_secs(5)) * ratio).min(Duration::from_secs(20));
	while !delay.is_zero() {
		let slice = delay.min(Duration::from_millis(100));
		tokio::time::sleep(slice).await;
		ctx.check_interrupt().await?;
		// Long waits must still respond to plugging the computer back in.
		if budget.pressure.battery && budget.sampled.elapsed() >= Duration::from_secs(2) {
			let previous = budget.pressure;
			budget.pressure = tokio::task::spawn_blocking(move || previous.refresh())
				.await
				.unwrap_or(previous);
			budget.sampled = Instant::now();
			if !budget.pressure.battery {
				break;
			}
		}
		delay -= slice;
	}
	budget.last = Instant::now();
	CURRENT.with(|b| b.set(budget));
	Ok(ratio > 0)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn thresholds_recover_with_headroom() {
		let mut p = Pressure::default();
		assert_eq!(p.ratio(false, false), 0);
		assert_eq!(p.ratio(true, false), 1);
		p.update(Some(1023), Some(20.), false);
		assert_eq!(p.ratio(false, false), 3);
		p.update(Some(1536), Some(20.), false);
		assert!(p.memory);
		p.update(Some(2048), Some(5.), true);
		assert!(!p.memory && p.hot);
		p.update(None, Some(10.), true);
		assert!(p.hot);
		assert_eq!(p.ratio(false, true), 23);
		assert_eq!(p.ratio(false, false), 15);
		p.update(None, Some(13.), true);
		assert_eq!(p.ratio(false, false), 15);
		p.update(None, None, false);
		assert_eq!(p.ratio(false, false), 0);
	}
}
