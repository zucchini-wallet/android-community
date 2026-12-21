//! Explicitly reviewed test-only settlement on the pinned Base Sepolia deployment.
use super::*;
use zucchini_wallet_vault::BaseBuySettlement;
const ADAPTER:&str="0x95a1eb7319fa11644aa669772e7334bd1df57d10";
const DEPOSIT:&str="0x81dbd926adbcbd8230808eb9d1372609244ad81e";
const TREASURY:&str="0xfb830ecd5e076848da900c6775067453e21cdbb3";
const TOKEN:&str="0x036cbd53842c5426634e7929541ec2318f3dcf7e";
#[derive(Deserialize,serde::Serialize,Clone)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Plan {plan_id:String,purchase_id:String,conversion_id:String,payer:String,adapter:String,deposit:String,treasury:String,token:String,chain_id:u64,total:String,service_fee:String,valid_after:u64,valid_before:u64,salt:String,nonce:String}
pub(super) struct Proposal {plan:Plan,terms:BaseBuySettlement,created:Instant}
fn failure()->Failure{Failure("invalid_test_settlement","Review a valid Base Sepolia test settlement for this wallet.")}
fn hex<const N:usize>(s:&str)->Result<[u8;N]>{let raw=s.strip_prefix("0x").ok_or_else(failure)?;if raw.len()!=N*2||!raw.bytes().all(|b|b.is_ascii_hexdigit()){return Err(failure());}let mut out=[0;N];for (i,b) in out.iter_mut().enumerate(){*b=u8::from_str_radix(&raw[i*2..i*2+2],16).map_err(|_|failure())?;}Ok(out)}
fn now()->Result<u64>{std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs()).map_err(|_|failure())}
fn encode(b:&[u8])->String{format!("0x{}",b.iter().map(|v|format!("{v:02x}")).collect::<String>())}
fn validate(p:&Plan,payer:&str,current:u64)->Result<BaseBuySettlement>{
 if p.chain_id!=84532||p.adapter.to_lowercase()!=ADAPTER||p.deposit.to_lowercase()!=DEPOSIT||p.treasury.to_lowercase()!=TREASURY||p.token.to_lowercase()!=TOKEN||p.payer.to_lowercase()!=payer.to_lowercase()
 || !((p.total=="2000000"&&p.service_fee=="1000000")||(p.total=="500000"&&p.service_fee=="0"))
 ||p.valid_after>=current||p.valid_before<=current||p.valid_before-p.valid_after>601||p.plan_id.len()!=36||!p.plan_id.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'){return Err(failure());}
 let total=p.total.parse::<u64>().map_err(|_|failure())?;let mut amount=[0;32];amount[24..].copy_from_slice(&total.to_be_bytes());
 let t=BaseBuySettlement{chain_id:84532,adapter:hex(&p.adapter)?,purchase_id:hex(&p.purchase_id)?,conversion_id:hex(&p.conversion_id)?,deposit:hex(&p.deposit)?,total:amount,service_fee:p.service_fee.parse().map_err(|_|failure())?,valid_after:p.valid_after,valid_before:p.valid_before,salt:hex(&p.salt)?};
 if t.authorization_nonce(&hex(payer)?).map_err(vault_error)?!=hex::<32>(&p.nonce)?{return Err(failure());}Ok(t)
}
pub(super) fn handle(r:&Request,s:&mut Session)->Result<Value>{
 let payer=s.vault.evm_account(0).map_err(vault_error)?.address;
 match r.operation.as_str(){
  "sepoliaTestAddress"=>Ok(json!({"payer":payer})),
  "prepareSepoliaTest"=>{
   s.sepolia_proposal=None;
   let raw=r.value.as_deref().filter(|v|v.len()<4096).ok_or_else(failure)?;
   let plan:Plan=serde_json::from_str(raw).map_err(|_|failure())?;
   let terms=validate(&plan,&payer,now()?)?;
   let result=serde_json::to_value(&plan).map_err(|_|failure())?;
   s.sepolia_proposal=Some(Proposal{plan,terms,created:Instant::now()});Ok(result)
  },
  "rejectSepoliaTest"=>{s.sepolia_proposal=None;Ok(json!({"rejected":true}))},
  "authorizeSepoliaTest"=>{
   if r.confirm!=Some(true)||s.path.is_none(){return Err(failure());}
   let id=r.proposal_id.as_deref().ok_or_else(failure)?;
   if let Some(saved)=s.db.native_metadata("sepolia_test_authorization").map_err(db_error)?{
    let saved:Value=serde_json::from_str(&saved).map_err(db_error)?;
    if saved["planId"]==id {persist(s)?;return Ok(saved);}
   }
   let p=s.sepolia_proposal.take().ok_or_else(failure)?;
   if p.plan.plan_id!=id||p.created.elapsed()>PROPOSAL_TTL{return Err(failure());}
   validate(&p.plan,&payer,now()?)?;
   let signature=s.vault.sign_base_buy_settlement(0,&p.terms).map_err(vault_error)?;
   let result=json!({"planId":id,"signature":encode(signature.as_bytes())});
   s.db.set_native_metadata("sepolia_test_authorization",&result.to_string()).map_err(db_error)?;
   persist(s)?;Ok(result)
  },
  _=>Err(failure())
 }
}

#[cfg(test)]
mod tests {
 use super::*;
 #[test]
 fn validates_independent_deployed_contract_fixture_and_rejects_changes() {
  let fixture:Value=serde_json::from_str(include_str!("../tests/fixtures/sepolia-settlement.json")).unwrap();
  let p:Plan=serde_json::from_value(fixture["plan"].clone()).unwrap();
  let at_review = p.valid_after + 1;
  assert_eq!(p.valid_before, 1_700_000_600); // Historical, never a live authorization.
  let terms=validate(&p,&p.payer,at_review).unwrap();
  let vault=RecoverySeedVault::from_mnemonic("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","").unwrap();
  assert_eq!(encode(vault.sign_base_buy_settlement(0,&terms).unwrap().as_bytes()),fixture["signature"].as_str().unwrap());
  for field in ["adapter","deposit","treasury","token","payer"] {
   let mut changed=fixture["plan"].clone();changed[field]=json!("0x1111111111111111111111111111111111111111");
   let changed:Plan=serde_json::from_value(changed).unwrap();assert!(validate(&changed,&p.payer,at_review).is_err());
  }
  let mut changed=p.clone();changed.chain_id=8453;assert!(validate(&changed,&p.payer,at_review).is_err());
  changed=p.clone();changed.service_fee="0".into();assert!(validate(&changed,&p.payer,at_review).is_err());
  assert!(validate(&p,&p.payer,p.valid_before).is_err());
 }
}
