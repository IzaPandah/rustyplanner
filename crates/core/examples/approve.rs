//! Solo per le prove: approva una proposta come farebbe la finestra, o legge lo stato dei server MCP.
//! approve <file.db> <id> | approve <file.db> mcp
fn main() {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("file"));
    let what = std::env::args().nth(2).expect("id");
    if what == "mcp" {
        for s in planner_core::mcp_running(&path) {
            println!("{}|{}|{}|{}", s.client, s.tool, s.busy, s.error);
        }
        return;
    }
    let mut db = planner_core::Db::open(&path).unwrap();
    println!("{}", db.approve(what.parse().expect("numero")).unwrap().text());
}
