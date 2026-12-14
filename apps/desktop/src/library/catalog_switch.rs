use super::LibraryController;

impl LibraryController {
    /// Cancel an import at its normal boundary; let Move to Trash finish
    /// and record its catalog half before the process is replaced.
    pub fn settle_for_catalog_switch(&mut self) -> Result<bool, String> {
        if self.importing.running() {
            self.stop_import()?;
            self.drain();
            return Ok(false);
        }
        self.drain();
        Ok(!self.trash_busy())
    }
}
