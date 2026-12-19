//! Reap each test server even if an assertion unwinds.
pub struct Process(pub std::process::Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
