const VARIABLES_A_JVM_TAKES_OPTIONS_FROM: [&std::ffi::CStr; 3] =
    [c"JAVA_TOOL_OPTIONS", c"JDK_JAVA_OPTIONS", c"_JAVA_OPTIONS"];

/// Takes the JVM options of the developer out of the environment of a test
/// binary, before its `main`. The file is included in the test binaries
/// built with `bridge-tests` that use `tests/common.rs`, the integration
/// tests, and in the unit tests of the library, which cannot use that file.
///
/// A test that loads a changelog with the library has the loader start
/// `java` from the test process, and the loader passes these variables on:
/// they cannot be cleared on a command, as `in_the_environment_of_the_tests`
/// of `tests/common.rs` does for the programs a test starts itself. A
/// process may change its own environment only while it has one thread, and
/// a test runs beside other tests. The functions the linker lists in
/// `.init_array` run before `main`, when no second thread exists.
#[used]
#[unsafe(link_section = ".init_array")]
static REMOVE_THE_JVM_OPTIONS_OF_THE_DEVELOPER_BEFORE_MAIN: extern "C" fn() = {
    extern "C" fn remove_the_jvm_options_of_the_developer() {
        unsafe extern "C" {
            fn unsetenv(name: *const std::ffi::c_char) -> std::ffi::c_int;
        }
        for variable in VARIABLES_A_JVM_TAKES_OPTIONS_FROM {
            // SAFETY: the process has no other thread yet, and the name is
            // a C string.
            unsafe { unsetenv(variable.as_ptr()) };
        }
    }
    remove_the_jvm_options_of_the_developer
};
