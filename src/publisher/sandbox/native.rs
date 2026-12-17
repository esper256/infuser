//! Native source play uses the project's own Godot HTTP adapter. Only this
//! disposable copy has a loopback bootstrap. No credentials or installed Play.
use super::*;

pub(super) fn prepare(project: &Path, root: &Path) -> Result<PathBuf> {
    ensure!(
        project.join("project.godot").is_file()
            && project.join("addons/infuser/infuser.gd").is_file(),
        "--godot needs project.godot and the Infuser add-on"
    );
    let dest = root.join("godot");
    let mut files = Vec::new();
    walk(project, project, &mut files)?;
    for (_, path) in files {
        let target = dest.join(path.strip_prefix(project)?);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::copy(path, target)?;
    }
    ensure!(
        !dest.join("sandbox.gd").exists() && !dest.join("override.cfg").exists(),
        "The copy needs sandbox.gd and override.cfg free"
    );
    fs::write(
        dest.join("sandbox.gd"),
        include_str!("../../../sdk/sandbox/native.gd"),
    )?;
    fs::write(
        dest.join("override.cfg"),
        "[application]\nconfig/use_custom_user_dir=true\nconfig/custom_user_dir_name=\"infuser-sandbox\"\n[infuser]\nsandbox=true\n[autoload]\nInfuser=\"*res://sandbox.gd\"\n",
    )?;
    Ok(dest)
}

pub(super) fn launch(project: &Path, host: &str, s: &Session) -> Result<Value> {
    let profile = if s.player == "guest" {
        &s.id
    } else {
        &s.player
    };
    let user = project.parent().unwrap().join(profile);
    fs::create_dir_all(&user)?;
    Ok(
        json!({"id":s.id,"argv":["env",format!("HOME={}",user.display()),format!("XDG_DATA_HOME={}",user.display()),format!("SANDBOX_ORIGIN=http://{host}"),format!("SANDBOX_TOKEN={}",s.token),"godot","--path",project]}),
    )
}
