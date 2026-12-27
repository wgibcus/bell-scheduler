#[link(name="kernel32")]
extern "system" {fn SetThreadExecutionState(flags:u32)->u32;}
#[derive(Default)]
pub struct PowerGuard { active:bool, failed:bool }
impl PowerGuard {
 pub fn update(&mut self,on:bool){
  if self.active!=on || self.failed {
   self.failed=unsafe{SetThreadExecutionState(0x80000000 | on as u32)}==0;
   if !self.failed {self.active=on;}
  }
 }
 pub fn warning(&self)->Option<&'static str>{self.failed.then_some("Windows sleep protection unavailable.")}
 pub fn status(&self)->&'static str{self.warning().unwrap_or(if self.active{"Automatic sleep blocked. Keep Windows signed in."}else{"Active schedules prevent automatic sleep."})}
}
impl Drop for PowerGuard {fn drop(&mut self){self.update(false)}}
