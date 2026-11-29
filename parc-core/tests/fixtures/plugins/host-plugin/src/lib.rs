//! Test plugin for the fragment host functions. `parc host <call>` with the
//! call's argument as `args` makes that host call, reads its result back with
//! `parc_host_read_result`, and outputs `before;<status>;<result>`: the
//! `before;` written first shows a host call doesn't clear the output.
//! Build: `cargo build --target wasm32-unknown-unknown --release`, then copy
//! `target/wasm32-unknown-unknown/release/host_plugin.wasm` to `host.wasm`.

#[link(wasm_import_module = "parc_host")]
extern "C" {
    fn parc_host_output(ptr: i32, len: i32);
    fn parc_host_log(level: i32, ptr: i32, len: i32);
    fn parc_host_read_result(ptr: i32, len: i32) -> i32;
    fn parc_host_fragment_get(ptr: i32, len: i32) -> i32;
    fn parc_host_fragment_search(ptr: i32, len: i32) -> i32;
    fn parc_host_fragment_list(ptr: i32, len: i32) -> i32;
    fn parc_host_fragment_create(ptr: i32, len: i32) -> i32;
    fn parc_host_fragment_update(ptr: i32, len: i32) -> i32;
}

static mut HEAP: [u8; 1 << 20] = [0u8; 1 << 20];
static mut HEAP_POS: usize = 0;

#[unsafe(no_mangle)]
pub extern "C" fn parc_alloc(size: i32) -> i32 {
    unsafe {
        let pos = HEAP_POS;
        let new_pos = pos + size as usize;
        if new_pos > (1 << 20) {
            return 0;
        }
        HEAP_POS = new_pos;
        core::ptr::addr_of_mut!(HEAP).cast::<u8>().add(pos) as i32
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn parc_free(_ptr: i32, _size: i32) {}

fn output(bytes: &[u8]) {
    unsafe { parc_host_output(bytes.as_ptr() as i32, bytes.len() as i32) }
}

#[unsafe(no_mangle)]
pub extern "C" fn parc_command(cmd_ptr: i32, cmd_len: i32, args_ptr: i32, args_len: i32) -> i32 {
    let (cmd, args) = unsafe {
        (
            core::slice::from_raw_parts(cmd_ptr as *const u8, cmd_len as usize),
            core::slice::from_raw_parts(args_ptr as *const u8, args_len as usize),
        )
    };
    output(b"before;");
    let log = b"host plugin called";
    unsafe { parc_host_log(1, log.as_ptr() as i32, log.len() as i32) };
    let call = match cmd {
        b"get" => parc_host_fragment_get,
        b"search" => parc_host_fragment_search,
        b"list" => parc_host_fragment_list,
        b"create" => parc_host_fragment_create,
        b"update" => parc_host_fragment_update,
        _ => {
            output(b"unknown");
            return 1;
        }
    };
    let n = unsafe { call(args.as_ptr() as i32, args.len() as i32) };
    if n < 0 {
        output(b"err;");
        return 0;
    }
    output(b"ok;");
    let buf = parc_alloc(n);
    let copied = unsafe { parc_host_read_result(buf, n) };
    if copied != n {
        output(b"short read");
        return 1;
    }
    unsafe { parc_host_output(buf, n) };
    0
}
