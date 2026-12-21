//! Mainnet Buy settlement: independent validation and durable single-use approval.
use super::*;
use zucchini_wallet_vault::BaseBuySettlement;
const ADAPTER:Option<&str>=Some("0xf4cda2d695112f74525a43080f91e9dca0cdc4f4"); // Verified Base mainnet deployment; gateway activation is separate.

const TREASURY:&str="0xfb830ecd5e076848da900c6775067453e21cdbb3";
const TOKEN:&str="0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
#[derive(Deserialize,serde::Serialize,Clone)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Plan {plan_id:String,buy_order_id:String,swap_order_id:String,purchase_id:String,conversion_id:String,payer:String,adapter:String,deposit:String,treasury:String,token:String,chain_id:u64,total:String,service_fee:String,valid_after:u64,valid_before:u64,salt:String,nonce:String}
pub(super) struct Proposal {plan:Plan,terms:BaseBuySettlement,created:Instant}
fn failure()->Failure{Failure("invalid_buy_settlement","Review a valid Buy settlement for this wallet. Mainnet deployment must be verified first.")}
fn hex<const N:usize>(s:&str)->Result<[u8;N]>{let raw=s.strip_prefix("0x").ok_or_else(failure)?;if raw.len()!=N*2||!raw.bytes().all(|b|b.is_ascii_hexdigit()){return Err(failure());}let mut out=[0;N];for (i,b) in out.iter_mut().enumerate(){*b=u8::from_str_radix(&raw[i*2..i*2+2],16).map_err(|_|failure())?;}Ok(out)}
fn now()->Result<u64>{std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs()).map_err(|_|failure())}
fn encode(b:&[u8])->String{format!("0x{}",b.iter().map(|v|format!("{v:02x}")).collect::<String>())}
fn validate(p:&Plan,payer:&str,current:u64)->Result<BaseBuySettlement>{
 validate_with_adapter(p,payer,current,ADAPTER.ok_or_else(failure)?)
}
fn validate_with_adapter(p:&Plan,payer:&str,current:u64,adapter:&str)->Result<BaseBuySettlement>{
 if p.chain_id!=8453||p.adapter.to_lowercase()!=adapter.to_lowercase()||p.treasury.to_lowercase()!=TREASURY||p.token.to_lowercase()!=TOKEN||p.payer.to_lowercase()!=payer.to_lowercase()
 || !(p.service_fee=="1000000"||p.service_fee=="0")
 ||p.valid_after>=current||p.valid_before<=current||p.valid_before-p.valid_after>601||p.plan_id.len()!=36||!p.plan_id.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'){return Err(failure());}
 for id in [&p.plan_id,&p.buy_order_id,&p.swap_order_id] {
  uuid_bytes(id)?;
 }
 let purchase=uuid_bytes(&p.buy_order_id)?;
 let conversion=uuid_bytes(&p.swap_order_id)?;
 use sha3::{Digest,Keccak256};
 if hex::<32>(&p.purchase_id)? != <[u8;32]>::from(Keccak256::digest(purchase))
  || hex::<32>(&p.conversion_id)? != <[u8;32]>::from(Keccak256::digest(conversion)) {return Err(failure());}
 let total=p.total.parse::<u64>().map_err(|_|failure())?;let mut amount=[0;32];amount[24..].copy_from_slice(&total.to_be_bytes());
 let t=BaseBuySettlement{chain_id:8453,adapter:hex(&p.adapter)?,purchase_id:hex(&p.purchase_id)?,conversion_id:hex(&p.conversion_id)?,deposit:hex(&p.deposit)?,total:amount,service_fee:p.service_fee.parse().map_err(|_|failure())?,valid_after:p.valid_after,valid_before:p.valid_before,salt:hex(&p.salt)?};
 if t.authorization_nonce(&hex(payer)?).map_err(vault_error)?!=hex::<32>(&p.nonce)?{return Err(failure());}Ok(t)
}
pub(super) fn handle(r:&Request,s:&mut Session)->Result<Value>{
 let payer=s.vault.evm_account(0).map_err(vault_error)?.address;
 match r.operation.as_str(){
  "buySettlementAddress"=>Ok(json!({"payer":payer})),
  "readBuySettlementAuthorization"=>{
   let id=r.proposal_id.as_deref().ok_or_else(failure)?;
   uuid_bytes(id)?;
   let saved=s.db.native_metadata(&format!("buy_settlement_authorization:{id}")).map_err(db_error)?;
   let authorization=saved.as_deref().map(serde_json::from_str::<Value>).transpose().map_err(db_error)?;
   Ok(json!({"authorization":authorization}))
  },
  "prepareBuySettlement"=>{
   s.buy_settlement_proposal=None;
   let raw=r.value.as_deref().filter(|v|v.len()<4096).ok_or_else(failure)?;
   let plan:Plan=serde_json::from_str(raw).map_err(|_|failure())?;
   let terms=validate(&plan,&payer,now()?)?;
   let result=serde_json::to_value(&plan).map_err(|_|failure())?;
   s.buy_settlement_proposal=Some(Proposal{plan,terms,created:Instant::now()});Ok(result)
  },
  "rejectBuySettlement"=>{s.buy_settlement_proposal=None;Ok(json!({"rejected":true}))},
  "authorizeBuySettlement"=>{
   if r.confirm!=Some(true)||s.path.is_none(){return Err(failure());}
   let id=r.proposal_id.as_deref().ok_or_else(failure)?;
   if let Some(saved)=s.db.native_metadata(&format!("buy_settlement_authorization:{id}")).map_err(db_error)?{
    let saved:Value=serde_json::from_str(&saved).map_err(db_error)?;
    if saved["planId"]==id {persist(s)?;return Ok(saved);}
   }
   let p=s.buy_settlement_proposal.take().ok_or_else(failure)?;
   if p.plan.plan_id!=id||p.created.elapsed()>PROPOSAL_TTL{return Err(failure());}
   validate(&p.plan,&payer,now()?)?;
   let signature=s.vault.sign_base_buy_settlement(0,&p.terms).map_err(vault_error)?;
   let result=json!({"planId":id,"signature":encode(signature.as_bytes())});
   s.db.set_native_metadata(&format!("buy_settlement_authorization:{id}"),&result.to_string()).map_err(db_error)?;
   persist(s)?;Ok(result)
  },
  _=>Err(failure())
 }
}


fn uuid_bytes(id:&str)->Result<[u8;16]> {
 if id.len()!=36 || [8,13,18,23].iter().any(|i|id.as_bytes()[*i]!=b'-') {return Err(failure());}
 hex(&format!("0x{}",id.replace('-',"")))
}

#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn identifier_parser_rejects_aliases_and_bad_lengths() {
  assert!(uuid_bytes("11111111-1111-4111-8111-111111111111").is_ok());
  for value in ["11111111111141118111111111111111", "11111111-1111-4111-8111-11111111111z", ""] {assert!(uuid_bytes(value).is_err());}
 }
 #[test] fn production_pin_is_verified() { assert!(ADAPTER.is_some()); }
}

#[cfg(test)]
mod signing_tests {
 use super::*;
 #[test] fn independent_mainnet_signature_and_order_binding() {
  let f:Value=serde_json::from_str(include_str!("../tests/fixtures/mainnet-buy-settlement.json")).unwrap();
  let p:Plan=serde_json::from_value(f["plan"].clone()).unwrap();
  assert_eq!(p.valid_before, 1_700_000_600); // Historical, never a live authorization.
  let terms=validate_with_adapter(&p,&p.payer,p.valid_after+1,&p.adapter).unwrap();
  let v=RecoverySeedVault::from_mnemonic("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","").unwrap();
  assert_eq!(encode(v.sign_base_buy_settlement(0,&terms).unwrap().as_bytes()),f["signature"].as_str().unwrap());
  let mut changed=p.clone();changed.buy_order_id="11111111-1111-4111-8111-111111111111".into();
  assert!(validate_with_adapter(&changed,&p.payer,p.valid_after+1,&p.adapter).is_err());
  assert!(validate(&p,&p.payer,p.valid_after+1).is_ok());
  let mut wrong_adapter=p.clone();wrong_adapter.adapter=p.deposit.clone();
  assert!(validate(&wrong_adapter,&p.payer,p.valid_after+1).is_err());
 }
}
