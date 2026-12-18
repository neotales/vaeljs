use vaeljs_std::os::{
    SysInfoError, cpus, disk_usage, hostname, loadavg, memory, network_interfaces, uptime,
};

#[test]
fn sysinfo_host_queries_succeed() {
    let host = hostname().expect("hostname");
    assert!(!host.trim().is_empty());

    let up = uptime().expect("uptime");
    assert!(up.is_finite() && up >= 0.0);

    let cpu_list = cpus().expect("cpus");
    assert!(!cpu_list.is_empty());
    for (idx, cpu) in cpu_list.iter().enumerate() {
        assert!(!cpu.model.is_empty());
        assert!(cpu.speed_mhz.is_finite() && cpu.speed_mhz >= 0.0);
        assert_eq!(cpu.logical_index as usize, idx);
    }

    let mem = memory().expect("memory");
    assert!(mem.total_bytes > 0);
    assert!(mem.available_bytes <= mem.total_bytes);
    assert!(mem.free_bytes <= mem.total_bytes);
    assert_eq!(mem.used_bytes, mem.total_bytes - mem.available_bytes);
    assert!(mem.swap_free_bytes <= mem.swap_total_bytes);

    let probe_path = if cfg!(windows) { "C:\\" } else { "/" };
    let disk = disk_usage(probe_path).expect("disk_usage");
    assert_eq!(disk.path, probe_path);
    assert!(disk.total_bytes > 0);
    assert!(disk.used_bytes <= disk.total_bytes);

    let loads = loadavg().expect("loadavg");
    for load in loads {
        assert!(load.is_finite() && load >= 0.0);
    }

    let ifaces = network_interfaces().expect("network_interfaces");
    assert!(!ifaces.is_empty());
    for entries in ifaces.values() {
        for entry in entries {
            assert!(!entry.address.is_empty());
            assert!(!entry.netmask.is_empty());
            assert!(!entry.mac.is_empty());
        }
    }
}

#[test]
fn disk_usage_rejects_invalid_paths() {
    assert!(matches!(disk_usage(""), Err(SysInfoError::InvalidInput(_))));
    assert!(matches!(
        disk_usage("bad\0path"),
        Err(SysInfoError::InvalidInput(_))
    ));
}
