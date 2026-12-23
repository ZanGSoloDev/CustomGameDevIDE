extends Node2D


func _ready() -> void:
	print("Game started")
	push_warning("This is a sample warning")
	$Player.take_damage(10)
	GameState.add_score(5)
	push_error("This is a sample error")


func _on_player_health_changed(value: int) -> void:
	%ScoreLabel.text = "Health: %d" % value
	print("Health is now ", value)
