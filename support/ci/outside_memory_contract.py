"""Installed snapshot contract for the daemon's optional host-memory counters."""


def verify_outside_memory(reading, *, settled=False):
    memory = reading["mem_info"]
    # The new client serializes each optional IPC scalar, including None.
    expected = {"gpu": memory["gpu_active"], "gpu_pool": memory["gpu_reclaim"],
                "zram": memory["zram_mem_used_verified"]}
    actual = reading["outside_memory"]
    if any(value is not None and (type(value) is not int or value < 0)
           for value in expected.values()):
        raise ValueError("Invalid optional host-memory counter")
    includes_apps = reading["includes_app_data"]
    total = memory["mem_total"]
    if type(includes_apps) is not bool or type(total) is not int or total < 0:
        raise ValueError("Invalid snapshot availability fields")
    full = includes_apps and total > 0
    if settled and not full:
        raise ValueError("Expected full settled host-memory snapshot")
    if not full:
        if actual is not None:
            raise ValueError("Reduced or incomplete snapshot must not publish outside memory")
        return
    if (not isinstance(actual, dict) or actual != expected or
            any(value is not None and type(value) is not int for value in actual.values())):
        raise ValueError("Outside-memory counters differ from the host IPC reply")
